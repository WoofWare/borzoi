//! The name of the assembly a project compiles to, from one evaluation of it
//! ([`compiled_assembly_name`]), certified over a **positive domain**.
//!
//! The name is what FCS names the assembly: the name of the file fsc's `-o:`
//! argument names, up to its last dot (`TcConfigBuilder.DecideNames`). The
//! SDK's `CoreCompile` passes `-o:$(IntermediateOutputPath)$(TargetName)$(TargetExt)`,
//! but a project can move it by many routes: an output switch in
//! `OtherFlags`, a line break in any argument fsc reads from its response
//! file, a replaced `CoreCompile`, a source spelled as an option, another
//! compiler. Listing those routes and declining each never converged: every
//! review found one more. So the derivation commits only inside a domain it
//! can state positively: every name a project sets from outside the .NET
//! install, as a property, an item type, an item's metadata, a global or an
//! environment variable, is one on an allow-list here, and each allowed
//! property's value matches the grammar listed beside it. Anything else is
//! [`CompiledAssemblyName::Unknown`]. The evaluation must be one made after
//! the project's restore (the build evaluates it again after restoring), and
//! no response file may hand the build switches the evaluation did not see.
//!
//! Each allowed name is held to the real build by
//! `tests/all/fsproj_assembly_name_perturbation_diff.rs`: it sets the name, at
//! each place it can be set from, to line-break and option-shaped values,
//! and asks of every name committed here that it be the one fsc's `-o:`
//! names in a real build (`borzoi_oracle_harness::msbuild_oracle::fsc_args`).
//! A name goes on a list only with that grading.
//!
//! **The environment** is a positive list. MSBuild reads every variable as a
//! property, so a variable keeps the evaluation in the domain only when it is
//! one of three kinds ([`classify_variable`]):
//!
//! - the toolchain's own, by exact name ([`TOOLCHAIN_VARIABLES`]), each value
//!   held to its shape (an absolute path, a list of them, or an on-off
//!   switch). The grading
//!   holds these fixed rather than perturbs them: its builds run in its own
//!   environment, so it cannot grade another value of one. That is sound
//!   because what they choose reaches fsc only through what the derivation
//!   reads and checks itself: the .NET install is the root it is handed
//!   (`dotnet_root`), whose SDK must be a verified one, and NuGet's settings,
//!   package folder and feeds act through the restore, whose result it reads
//!   (`RestoreSuccess`, the assets file);
//! - an allowed property, held to its grammar;
//! - one of [`ALLOWED_ENVIRONMENT`], graded inert by name.
//!
//! Every other variable declines; so do two whose names differ only by case,
//! which MSBuild reads as one property by an order the walk does not
//! reproduce, and the loader's and launcher's ([`launcher_variable`]), which
//! nothing admits.
//!
//! **The register is keyed by what fsc receives.** Everything fsc is handed
//! arrives through a parameter of the SDK's `<Fsc>` invocation, a finite set
//! fixed per SDK. [`FSC_PARAMETERS`] lists each one and what feeds it (item
//! types, properties, or a literal), and [`BUILD_TIME_SITES`] every place the
//! SDK's targets add to those at build time, each with the [`Gate`] that keeps
//! it within the domain. `tests/all/fsc_parameter_register.rs` reads each verified
//! SDK's targets and fails on a parameter, a feed or a build-time site the
//! register does not hold, so a new SDK, or a source nobody accounted for,
//! fails a test. The gates the derivation applies to what feeds them:
//!
//! | Feed | Gate |
//! |---|---|
//! | A property, and every value it held | a name set outside the install is on `ALLOWED_PROPERTIES` (from documents, globals or variables) or `RESTORE_PROPERTIES` (from NuGet's own file only); every value it held, each write outside the install, its final value, its global and its variable, is in its grammar; any other only the SDK writes |
//! | An item type's declarations | item types on `ALLOWED_ITEM_TYPES` (`RESTORE_ITEM_TYPES` from NuGet's file only), metadata names on `ALLOWED_METADATA` (`RESTORE_METADATA` from NuGet's file only); Compile items read as source files (not as options, assemblies or resources) |
//! | The default item globs | every file under the project's directory but `bin/`, `obj/` and hidden directories ([`default_item_files`]) has a name without control characters or `%` (which MSBuild decodes as an escape) |
//! | The reference set | every path the caller builds its assembly env from ([`ReferencePaths`]) is absolute, without control characters, not option-shaped |
//! | Package content files | every build action is on [`ADMITTED_CONTENT_ACTIONS`] ([`ContentFiles`]) |
//! | Documents | no build code outside the install; no condition outside the install but in NuGet's restore files (#993: MSBuild respells a backslash by its working directory, which the walk takes to be the project's folder, and a build started elsewhere, from a solution's or a referencing project's folder, may compare another spelling); no item wildcard outside the install (a glob's match keeps the glob's spelling, which the walk's path does not); no expansion (`$(`, `@(`, `%(`) outside the install but in NuGet's restore files (the build process sets variables in its own environment, `_MSBUILDTLENABLED` among them, and the walk's list of them is read from source, not probed); no response file beside MSBuild, beside the project or above it ([`crate::AutoResponseFile::Absent`]); no `NotImported` site's file imported; no workload manifest from outside the install, and none a grading run of the SDK did not load ([`verified_manifests`]: manifests change apart from the SDK); the project's path without control characters |
//! | The environment | each variable as [`classify_variable`] finds it: the toolchain's own ([`TOOLCHAIN_VARIABLES`], exact names) held fixed, its value of its shape ([`ToolchainValue`]: an absolute path, a list of them, or an on-off switch); `ALLOWED_PROPERTIES` held to their grammars; `ALLOWED_ENVIRONMENT` graded inert; no two variables naming one property ([`environment_decline`]) |
//! | The SDK | fixed per install; only an SDK a whole sweep has graded commits ([`verified_sdks`]) |
//!
//! Assumed rather than checked: that the assets file is the restore of the
//! project's current inputs, as the LSP's assembly env assumes it (#1044).
//!
//! A finding that names an input reaching fsc other than through a registered
//! parameter and its sites means the coverage test is wrong: fix the test
//! first, then the register.

use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};

use crate::observed::Observer;
use crate::{AutoResponseFile, ParsedProject, PropertyRead};

/// What a value must look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grammar {
    /// `true` or `false`, in any case.
    Bool,
    /// One of these, in any case.
    OneOf(&'static [&'static str]),
    /// A target framework: an ASCII letter, then ASCII letters, digits, `.`
    /// and `-`.
    Framework,
    /// Target frameworks, separated by `;` (each trimmed).
    Frameworks,
    /// A file name fsc reads as nothing else: an ASCII letter, digit or `_`,
    /// then those, `.` and `-`, not ending in `.`.
    FileName,
    /// A dotted identifier: ASCII letters, digits, `_` and `.`, not starting
    /// with a digit or `.`.
    DottedIdentifier,
    /// Diagnostic codes: ASCII letters, digits, `;`, `,` and spaces.
    Codes,
    /// A version: ASCII letters, digits, `.`, `+` and `-`.
    Version,
    /// Text with no control character (a line break among them).
    Text,
    /// A path: no control character or `;`, and no start fsc reads as an
    /// option, a response file or a comment (`-`, `@`, `#`).
    Path,
    /// Paths of [`Grammar::Path`], separated by `;` (each trimmed).
    Paths,
    /// fsc options, separated by spaces: each `-` or `--`, a lower-case name
    /// (ASCII letters and digits, starting with a letter), then nothing, `+`,
    /// `-`, or `:` and ASCII letters, digits, `.`, `,`, `;`, `_` and `-`; and
    /// no name `o` or `out`, which set the output.
    FscOptions,
}

impl Grammar {
    /// Whether `value` is in the grammar.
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

/// What may follow an option of [`FSC_OPTIONS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionTail {
    /// Nothing: a build handing fsc `-O+` or `-g-` fails, though `-O` and
    /// `-g` compile (measured on the verified SDK).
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
    /// The tails `fsproj_assembly_name_perturbation_diff` builds an option
    /// with, one of each form the tail admits.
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

/// The options [`Grammar::FscOptions`] admits, each spelt as fsc reads it
/// (`CompilerOptions.fs`: a long option behind `--`, the one-letter ones
/// behind `-`), with what may follow. None names the output, a response file
/// or a source. `fsproj_assembly_name_perturbation_diff` builds a project
/// with each in every form [`OptionTail::samples`] gives and requires fsc to
/// compile it to the name the derivation commits to.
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

/// The properties a project may set from outside the .NET install (in a
/// document, as a global or as an environment variable) and stay in the
/// domain, each with the grammar its evaluated value must match.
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

/// The item types a document outside the .NET install may define and stay in
/// the domain. Compile items are further held to read as source files.
pub const ALLOWED_ITEM_TYPES: &[&str] = &["Compile", "Content", "None", "PackageReference"];

/// The properties NuGet's restore writes into the project's
/// `obj/<project file>.nuget.g.props` ([`restore_props`]), with their
/// grammars. Each stays in the domain only when that file alone defines it,
/// never set in another document, as a global or in the environment: a
/// project cannot then supply the evidence that it was restored
/// (`RestoreSuccess`) itself.
pub const RESTORE_PROPERTIES: &[(&str, Grammar)] = &[
    ("NuGetPackageFolders", Grammar::Paths),
    ("NuGetPackageRoot", Grammar::Path),
    ("NuGetProjectStyle", Grammar::OneOf(&["PackageReference"])),
    ("NuGetToolVersion", Grammar::Version),
    ("ProjectAssetsFile", Grammar::Path),
    ("RestoreSuccess", Grammar::Bool),
    ("RestoreTool", Grammar::OneOf(&["NuGet"])),
];

/// The prefix of the properties NuGet's restore writes for a package's folder
/// (`PkgFSharp_Core`), held as [`RESTORE_PROPERTIES`] are, with
/// [`Grammar::Path`].
pub const RESTORE_PROPERTY_PREFIX: &str = "Pkg";

/// The item types NuGet's restore writes into the same file, held as
/// [`RESTORE_PROPERTIES`] are.
pub const RESTORE_ITEM_TYPES: &[&str] = &["SourceRoot"];

/// The item metadata NuGet's restore writes into the same file on the items it
/// declares for the packages' content files, held as [`RESTORE_PROPERTIES`]
/// are.
pub const RESTORE_METADATA: &[&str] = &[
    "NuGetItemType",
    "NuGetPackageId",
    "NuGetPackageVersion",
    "Pack",
    "Private",
];

/// The file NuGet's restore writes for the project at `project_path`:
/// `obj/<project file>.nuget.g.props` beside it. `BaseIntermediateOutputPath`,
/// which moves it, is on no list.
pub fn restore_props(project_path: &Path) -> Option<PathBuf> {
    let name = project_path.file_name()?.to_str()?;
    Some(
        project_path
            .parent()?
            .join("obj")
            .join(format!("{name}.nuget.g.props")),
    )
}

/// The item metadata a document outside the .NET install may set and stay in
/// the domain.
pub const ALLOWED_METADATA: &[&str] = &[
    "CopyToOutputDirectory",
    "ExcludeAssets",
    "IncludeAssets",
    "Link",
    "PrivateAssets",
    "Version",
    "Visible",
];

/// Environment variables beyond the toolchain's own ([`TOOLCHAIN_VARIABLES`])
/// and the [`ALLOWED_PROPERTIES`] that may be set and stay in the domain,
/// each graded inert by `fsproj_assembly_name_perturbation_diff` (set to
/// line-break and option-shaped values, held to fsc's `-o:` and to the plain
/// project's whole command line).
pub const ALLOWED_ENVIRONMENT: &[&str] = &[
    "EDITOR", "LANG", "LC_ALL", "LC_CTYPE", "LOGNAME", "OLDPWD", "PAGER", "PWD", "SHELL", "SHLVL",
    "TERM", "TZ", "USER",
];

/// The shape a toolchain variable's value must have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ToolchainValue {
    /// One absolute path.
    Path,
    /// A list of absolute paths, as the platform separates `PATH`'s.
    SearchPath,
    /// A `;`-separated list of package sources, each an absolute path (a
    /// feed's URL declines: the grading's sources are folders).
    Sources,
    /// One of the CLI's on-off switches: `1`, `0`, `true` or `false`, in any
    /// case.
    Switch,
}

impl ToolchainValue {
    /// Whether `value` has this shape: no control character anywhere, no `%`
    /// (MSBuild reads the value as escaped text, so `%3B` would separate two
    /// entries the shape never saw), and every path absolute, so it names one
    /// place whatever directory reads it.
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

/// The toolchain's own variables, each by its exact name and with the shape
/// its value must have, which the grading holds fixed rather than perturbs
/// (see the module documentation for why that is sound): `PATH`,
/// `DOTNET_ROOT` and `DOTNET_CLI_HOME` choose the .NET install and its CLI's
/// state, `HOME`, `NUGET_PACKAGES` and `RestoreSources` NuGet's settings,
/// package folder and feeds, `TMPDIR` the temporary directory, and
/// `MSBuildUserExtensionsPath` is what MSBuild computes for itself and an
/// evaluation is handed as a variable. The CLI's switches the grading's own
/// builds run under are held fixed too, not graded: NuGet reads
/// `DOTNET_NUGET_SIGNATURE_VERIFICATION` itself while it extracts packages,
/// which no scan of the SDK's files sees, and what the restore does reaches
/// fsc only through its result, which the derivation reads.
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

/// Whether `name`, exactly, is one of [`TOOLCHAIN_VARIABLES`]. One differing
/// from it only by case is not: a tool reading `HOME` does not read `home`,
/// which MSBuild reads as the property `HOME`.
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

/// The prefixes of the variables read before any code of the install runs,
/// each compared without case: the dynamic loader's (`LD_`, ld.so(8);
/// `DYLD_`, dyld(1)), which load other code into every process of the build,
/// and the functions bash(1) imports from the environment (`BASH_FUNC_`), for
/// a `dotnet` that is a script (the Nix wrapper is one).
pub const LAUNCHER_PREFIXES: &[&str] = &["BASH_FUNC_", "DYLD_", "LD_"];

/// The variables read before any code of the install runs, beside
/// [`LAUNCHER_PREFIXES`]: the files a shell running a script runs first
/// (bash's `BASH_ENV`, a POSIX shell's `ENV`).
pub const LAUNCHER_VARIABLES: &[&str] = &["BASH_ENV", "ENV"];

/// Whether `name` is one of the launcher's ([`LAUNCHER_PREFIXES`],
/// [`LAUNCHER_VARIABLES`]), compared without case. Such a variable declines
/// before any list is consulted, so no list can come to admit one.
pub fn launcher_variable(name: &str) -> bool {
    on_list(LAUNCHER_VARIABLES, name)
        || LAUNCHER_PREFIXES.iter().any(|prefix| {
            name.get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        })
}

/// What an environment variable is to the derivation ([`classify_variable`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariableClass {
    /// One of the toolchain's own ([`TOOLCHAIN_VARIABLES`], exact name),
    /// held fixed, whose value must have this shape.
    Toolchain(ToolchainValue),
    /// Read by the loader or the launcher before the install's code runs
    /// ([`launcher_variable`]): declined.
    Launcher,
    /// One of [`ALLOWED_PROPERTIES`] (in any case), whose value must match
    /// this grammar.
    AllowedProperty(Grammar),
    /// One of [`ALLOWED_ENVIRONMENT`] (in any case).
    Graded,
    /// On no list: declined.
    Unlisted,
}

impl VariableClass {
    /// Whether a variable of this class keeps the evaluation in the domain
    /// (an allowed property's value aside, which the derivation checks with
    /// the rest).
    pub fn admitted(self) -> bool {
        !matches!(self, VariableClass::Launcher | VariableClass::Unlisted)
    }
}

/// What the variable `name` is to the derivation: the loader's or the
/// launcher's, the toolchain's own (exact name), an allowed property, one of
/// [`ALLOWED_ENVIRONMENT`], or on no list, in that order.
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

/// Why the environment `environment` takes an evaluation out of the domain,
/// or `None` when it does not (an allowed property's value aside, which the
/// derivation checks with the rest): the first of [`environment_declines`].
pub fn environment_decline(environment: &HashMap<String, String>) -> Option<NameDecline> {
    environment_declines(environment).into_iter().next()
}

/// Every reason the environment `environment` takes an evaluation out of the
/// domain, in variable name order (so the same however the map is ordered):
/// a variable [`classify_variable`] does not admit; a toolchain variable whose
/// value is not of its shape (named by its shape, never its value, which may
/// hold a feed's credentials); and two variables whose names differ only by
/// case, which MSBuild reads as one property by an order the walk does not
/// reproduce.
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

/// The name of the assembly a project compiles to, as FCS names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompiledAssemblyName {
    /// The build's compiler compiles to exactly this name.
    Known(String),
    /// The project is outside the domain, for this reason.
    Unknown(NameDecline),
}

/// Why [`compiled_assembly_name`] declines.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum NameDecline {
    /// The walk did not see all of the build's content, or the SDK's own
    /// files were imported in an arrangement it did not choose: which.
    HiddenContent(String),
    /// The SDK the evaluation resolved is not one the derivation has been
    /// graded against ([`verified_sdks`]): its version directory.
    UngradedSdk(String),
    /// The evaluation is the outer build of a multi-targeted project, which
    /// compiles nothing itself ([`inner_builds`] lists the builds that do),
    /// or the walk cannot tell whether it is.
    OuterBuild,
    /// [`inner_builds`] was asked of an evaluation that is not the outer build
    /// of a multi-targeted project, or of which the walk cannot tell whether
    /// it is.
    NotOuterBuild,
    /// The outer build's `TargetFrameworks` is a global, is not a value the
    /// walk trusts in [`Grammar::Frameworks`], holds whitespace, names no
    /// framework, names one twice ignoring case, or splits otherwise once its
    /// escapes are read: its read.
    TargetFrameworks(String),
    /// The evaluation was made before the project was restored (no trusted
    /// `RestoreSuccess` from NuGet's `obj/*.nuget.g.props`). The build
    /// evaluates the project again after its restore, which may see files
    /// this evaluation did not.
    Unrestored,
    /// A response file (one beside MSBuild, a project-local `MSBuild.rsp`, a
    /// `Directory.Build.rsp`)
    /// holds switches the build's command line reads and the evaluation did
    /// not (a global, say), or the evaluation did not look for one.
    ResponseFile,
    /// A document outside the .NET install defines a target, registers a
    /// task, selects the targets a build runs, or writes a property from a
    /// target.
    BuildCode,
    /// A document outside the .NET install, other than NuGet's restore files,
    /// holds a condition: which. A build started elsewhere than the project's
    /// folder, where the walk asks, may compare a value MSBuild respells by
    /// its working directory otherwise (#993), and so choose a write, an item
    /// or an import the walk does not.
    Conditional(String),
    /// A document outside the .NET install, other than NuGet's restore files,
    /// expands a property, an item or metadata: which. The build process
    /// sets variables in its own environment (`_MSBUILDTLENABLED` among
    /// them), and the walk's list of them is read from source, not proved
    /// complete, so an expansion may read a value the walk does not.
    Expansion(String),
    /// A document outside the .NET install has an item operation with a
    /// wildcard: which. An item a glob matched keeps the glob's spelling of
    /// its directory, which is what fsc reads (`@sub/../Args.fs`, a response
    /// file), and the walk's resolved path does not.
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
    /// An environment variable is set that [`classify_variable`] declines:
    /// which.
    Environment(String),
    /// A toolchain variable's value is not of its shape: the variable, and
    /// the shape (never the value, which may hold a feed's credentials).
    ToolchainValue(String, ToolchainValue),
    /// Two environment variables whose names differ only by case, which
    /// MSBuild reads as one property by an order the walk does not reproduce.
    OneProperty(String, String),
    /// An allowed property held a value outside its grammar, or one the walk
    /// is not certain of, at some point of the evaluation (its final value,
    /// any write a document outside the install made, its global or its
    /// environment variable): the property, and the value.
    Value(String, String),
    /// A file the SDK's default item globs can match has a name outside the
    /// path grammar, or the files were not listed: which.
    FileName(String),
    /// A path fsc is handed as a reference is not absolute, holds a control
    /// character or starts like an option, or the references were not read:
    /// which.
    ReferencePath(String),
    /// A package content file has a build action that reaches fsc, or the
    /// content files were not read: which.
    ContentFile(String),
    /// The evaluation imported an SDK file whose build-time additions the
    /// register holds unreached ([`Gate::NotImported`]): which.
    NotImported(String),
    /// The evaluation loaded a workload manifest from outside the .NET install
    /// (a user-local one), or one no grading run of the SDK loaded
    /// ([`verified_manifests`]): which.
    WorkloadManifest(String),
    /// The project's path holds a control character: the SDK spells its
    /// directory into fsc's arguments (`--pathmap:`), and its name into the
    /// generated sources'.
    ProjectPath,
    /// `TargetName` is not a trusted [`Grammar::FileName`], or `TargetExt` not
    /// a trusted `.dll` or `.exe`.
    Name,
    /// The walk is not certain of the Compile items, or fsc may read one as
    /// something other than a source file.
    Sources,
}

/// The files under a project's directory that the SDK's default item globs
/// can match ([`default_item_files`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultItemFiles {
    /// Not listed.
    Unread,
    /// The walk could not list them, for this reason.
    Declined(String),
    /// These, as absolute paths.
    Listed(Vec<PathBuf>),
}

/// The files the SDK's default item globs can match for the project at
/// `project_path`: every file under its directory (`**/*`, the default `None`
/// glob, a superset of the default `EmbeddedResource` glob `**/*.resx`, whose
/// items reach fsc as `--resource:` arguments), but for the SDK's fixed
/// excludes, which the walk does not enter: `bin/` and `obj/` beside the
/// project and every hidden directory. Listed through `observer`. A link
/// declines: the globs follow one, and it may lead anywhere.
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

/// The paths fsc is handed as references (`-r:`) for the project: the set the
/// caller builds its assembly env from, the assets file's package and
/// framework compile assets. (Project references are outside the domain: the
/// `ProjectReference` item type is on no list.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferencePaths {
    /// Not read.
    Unread,
    /// These.
    Listed(Vec<PathBuf>),
}

/// The content files the project's packages contribute, by the assets file's
/// `contentFiles` entries: each one's path and build action. The SDK's
/// `RunProduceContentAssets` adds each to the item type its build action
/// names, so one whose action is `Compile` or `EmbeddedResource` reaches fsc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentFiles {
    /// Not read.
    Unread,
    /// These, as `(path, build action)`.
    Listed(Vec<(String, String)>),
}

/// The content-file build actions the domain admits: those naming an item
/// type no `Fsc` parameter is fed from ([`FSC_PARAMETERS`]). A package content
/// file with any other action declines.
pub const ADMITTED_CONTENT_ACTIONS: &[&str] = &["None", "Content"];

/// What the caller hands the derivation beside the evaluation: what the
/// evaluation saw of the process, and what it reads from the file system and
/// the assets file for the same project.
#[derive(Debug, Clone, Copy)]
pub struct NameInputs<'a> {
    /// The process environment the evaluation saw.
    pub environment: &'a HashMap<String, String>,
    /// The global properties it was made under.
    pub globals: &'a HashMap<String, String>,
    /// The files the SDK's default item globs can match.
    pub files: &'a DefaultItemFiles,
    /// The reference set the caller builds its assembly env from.
    pub references: &'a ReferencePaths,
    /// The packages' content files.
    pub content: &'a ContentFiles,
}

/// What feeds one parameter of the SDK's `<Fsc>` invocation in
/// `FSharp/Microsoft.FSharp.Targets`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feed {
    /// A literal the invocation spells out.
    Literal,
    /// These properties' values. A property the domain admits is held to its
    /// grammar over every value it held; any other only the SDK writes. Each
    /// write the SDK's targets make at build time is a [`BuildTimeSite`].
    Properties(&'static [&'static str]),
    /// These item types' items. An item type the domain admits is held to its
    /// rules; any other only the SDK declares. Each addition the SDK's targets
    /// make at build time is a [`BuildTimeSite`].
    Items(&'static [&'static str]),
}

/// One parameter of the SDK's `<Fsc>` invocation, and what feeds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FscParameter {
    /// The parameter's name, as the invocation spells it.
    pub name: &'static str,
    /// Its value exactly as MSBuild decodes it: the whole
    /// expression, so an input [`Self::feed`] does not name (item metadata, a
    /// property function) is a difference.
    pub expression: &'static str,
    /// What feeds it.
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

/// Why a [`BuildTimeSite`] cannot move what fsc is handed past the domain's
/// gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// It re-adds, reorders or re-labels the type's own items.
    Restates,
    /// It adds a file the SDK writes under `IntermediateOutputPath`, named from
    /// properties the domain holds to grammars or only the SDK writes.
    Generated,
    /// It adds the packages' content files under the item types their build
    /// actions name: [`ContentFiles`], of which the domain admits only
    /// [`ADMITTED_CONTENT_ACTIONS`].
    PackageContent,
    /// It adds items made from `EmbeddedResource` items: the default `.resx`
    /// glob's (held to the file-name grammar, [`default_item_files`]), and the
    /// packages' content files' ([`Gate::PackageContent`]). A project's own are
    /// on no list.
    EmbeddedResources,
    /// It adds the reference set: [`ReferencePaths`].
    References,
    /// It selects from the Compile items, which the item rule holds (SourceLink
    /// embedding the sources source control does not track).
    FromCompile,
    /// It runs only for project references, whose item type is on no list.
    ProjectReferences,
    /// It is in a file an F# project of the domain does not import: another
    /// language's or another SDK's targets. The derivation declines an
    /// evaluation that imported one, by the file's canonical place in the SDK
    /// ([`crate::ParsedProject::imported_sdk_files`]).
    NotImported,
    /// It writes the property from properties alone, which the property rule
    /// covers.
    Properties,
    /// It writes `PathMap` from the `SourceRoot` items: the restore's package
    /// folder (held to its grammar) and SourceLink's repository root (an
    /// ancestor of the project's directory, held to the project-path rule).
    SourceRoots,
    /// It runs only under this, which no project of the domain can set.
    Unreachable(&'static str),
}

/// One write the SDK's targets make, at build time (inside a `<Target>`), to an
/// item type or property an [`FscParameter`] is fed from: each write its own
/// row, so a new one in a target the register already names is unregistered.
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
    /// The write itself, each value exactly as MSBuild decodes it: an item's operation and value,
    /// its other attributes sorted and its metadata elements
    /// (`Include=@(Embed) KeepDuplicates=false`); a property's value; or a
    /// task output's task, its inputs sorted, and the output parameter
    /// (`CreateItem(Include=@(_ProcessedContentItems)) Output=Include`).
    pub write: &'static str,
    /// Every condition it runs under, outermost first, each exactly as
    /// written: its target's, its group's or its task's, and its own.
    pub conditions: &'static [&'static str],
    /// Why it stays within the domain.
    pub gate: Gate,
}

/// **The register.** Every parameter the verified SDKs' `<Fsc>` invocation
/// passes, and what feeds it: everything fsc receives arrives through one of
/// them. `tests/all/fsc_parameter_register.rs` reads each verified SDK's targets
/// and fails if a parameter, its expression or its feed differs from this.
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

/// Every build-time addition the verified SDKs' targets make to what
/// [`FSC_PARAMETERS`] is fed from, with its gate. The same test scans every
/// `.targets` and `.props` file of each verified SDK and fails on a site not
/// here, or one here it does not find.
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

/// The SDKs (version directories, `10.0.401`) the derivation has been graded
/// against: a grading run of `tests/all/fsproj_assembly_name_perturbation_diff.rs`
/// writes the list, and a test there fails, printing how to regenerate it,
/// when the devshell's SDK is not on it. The SDK's files are part of what
/// the derivation's domain trusts, so an SDK nobody graded declines.
pub fn verified_sdks() -> impl Iterator<Item = &'static str> {
    verified_lines().filter(|line| !line.contains(' '))
}

/// The workload manifest files the grading run of the SDK `sdk` loaded, each
/// by its path under the install's `sdk-manifests`
/// (`10.0.100/microsoft.net.workload.mono.toolchain.current/10.0.112/WorkloadManifest.targets`:
/// feature band, manifest and its version). A manifest is installed apart
/// from the SDK, by a workload update, into a directory of its own version,
/// so the same SDK can load another; the derivation commits only for the
/// manifests its SDK was graded with ([`crate::ParsedProject::workload_manifest_files`]).
pub fn verified_manifests(sdk: &str) -> impl Iterator<Item = &'static str> + '_ {
    verified_lines().filter_map(move |line| {
        let mut words = line.splitn(3, ' ');
        (words.next() == Some(sdk) && words.next() == Some("manifest"))
            .then(|| words.next())
            .flatten()
    })
}

/// The version directory of the SDK `parsed` resolved, when it is the
/// canonical .NET layout (`<dotnet>/sdk/<version>/Sdks/Microsoft.NET.Sdk/Sdk`);
/// another layout (a NuGet SDK, a custom resolver's) has no verified version.
pub fn resolved_sdk_version(parsed: &ParsedProject) -> Option<String> {
    let root = parsed.resolved_sdk_root.as_deref()?;
    let version_dir = crate::evaluator::dotnet_sdk_version_dir(root)?;
    Some(version_dir.file_name()?.to_str()?.to_string())
}

/// [`CompiledAssemblyName`] of the project at `project_path`, from one
/// evaluation of it (`parsed`) and the [`NameInputs`] beside it.
pub fn compiled_assembly_name(
    project_path: &Path,
    parsed: &ParsedProject,
    inputs: &NameInputs<'_>,
) -> CompiledAssemblyName {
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
    let decided = graded_sdk(parsed, graded, manifest_graded)
        .and_then(|()| decide(project_path, parsed, inputs));
    match decided {
        Ok(name) => CompiledAssemblyName::Known(name),
        Err(decline) => CompiledAssemblyName::Unknown(decline),
    }
}

/// The inner builds the outer evaluation `parsed` of the project at
/// `project_path` dispatches, as the `TargetFramework` global each is built
/// under, in its order; or why the derivation cannot list them.
///
/// The SDK's outer build (`Microsoft.Common.CrossTargeting.targets`,
/// `_ComputeTargetFrameworkItems`) builds the project once per entry of
/// `TargetFrameworks`, split on `;`, each trimmed, the empty ones dropped and
/// the rest made distinct, with `TargetFramework` set to the entry as a
/// global. The list is committed only where `TargetFrameworks` is a value the
/// walk trusts in [`Grammar::Frameworks`], holding no whitespace (a value
/// holding whitespace is not graded) and no entry twice in any case, and is not a global (a place the grading cannot set it:
/// a global's value cannot carry a `;`); and the outer evaluation is in the
/// domain [`compiled_assembly_name`] holds an evaluation to (every name set
/// from outside the install listed, no build code, an SDK graded), short of
/// what only an inner build compiles: so nothing outside the install can move
/// the dispatch.
///
/// Evaluate each inner build under the outer evaluation's globals with its
/// `TargetFramework` added, and ask [`compiled_assembly_name`] of that
/// evaluation: what it commits to is the name in that inner build's own `Fsc`
/// invocation.
pub fn inner_builds(
    project_path: &Path,
    parsed: &ParsedProject,
    inputs: &NameInputs<'_>,
) -> Result<Vec<String>, NameDecline> {
    let graded = |version: &str| verified_sdks().any(|sdk| sdk == version);
    let manifest_graded =
        |version: &str, manifest: &str| verified_manifests(version).any(|m| m == manifest);
    inner_builds_graded(project_path, parsed, inputs, &graded, &manifest_graded)
}

/// [`inner_builds`], with `graded` saying which SDKs count as graded, as
/// [`compiled_assembly_name_graded`] has it.
pub(crate) fn inner_builds_graded(
    project_path: &Path,
    parsed: &ParsedProject,
    inputs: &NameInputs<'_>,
    graded: &dyn Fn(&str) -> bool,
    manifest_graded: &dyn Fn(&str, &str) -> bool,
) -> Result<Vec<String>, NameDecline> {
    graded_sdk(parsed, graded, manifest_graded)?;
    in_domain(project_path, parsed, inputs, Build::Outer)?;
    let read = parsed.property("TargetFrameworks");
    let decline = || NameDecline::TargetFrameworks(format!("{read:?}"));
    if inputs
        .globals
        .keys()
        .any(|name| name.eq_ignore_ascii_case("TargetFrameworks"))
    {
        return Err(decline());
    }
    let PropertyRead::Value(value) = &read else {
        return Err(decline());
    };
    if !Grammar::Frameworks.admits(value) || value.contains(char::is_whitespace) {
        return Err(decline());
    }
    let frameworks: Vec<String> = value
        .split(';')
        .map(str::trim)
        .filter(|framework| !framework.is_empty())
        .map(str::to_string)
        .collect();
    // The evaluator splits the escaped text, as MSBuild does: an escaped `;`
    // is no separator to it, and is to the unescaped value.
    let repeated = frameworks.iter().enumerate().any(|(at, framework)| {
        frameworks[..at]
            .iter()
            .any(|earlier| earlier.eq_ignore_ascii_case(framework))
    });
    if frameworks.is_empty() || repeated || frameworks != parsed.target_frameworks {
        return Err(decline());
    }
    Ok(frameworks)
}

/// That the SDK `parsed` resolved, and each workload manifest it loaded, is
/// one the derivation has been graded against.
fn graded_sdk(
    parsed: &ParsedProject,
    graded: &dyn Fn(&str) -> bool,
    manifest_graded: &dyn Fn(&str, &str) -> bool,
) -> Result<(), NameDecline> {
    let version = match resolved_sdk_version(parsed) {
        Some(version) if graded(&version) => version,
        Some(version) => return Err(NameDecline::UngradedSdk(version)),
        None => return Err(NameDecline::HiddenContent("no SDK resolved".to_string())),
    };
    if let Some(manifest) = parsed
        .workload_manifest_files
        .iter()
        .find(|manifest| !manifest_graded(&version, manifest))
    {
        return Err(NameDecline::WorkloadManifest(manifest.clone()));
    }
    Ok(())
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

/// Which build an evaluation is held to be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Build {
    /// A build that compiles: a project that targets one framework, or an
    /// inner build of one that targets several.
    Compiling,
    /// The outer build of a project that targets several frameworks.
    Outer,
}

fn decide(
    project_path: &Path,
    parsed: &ParsedProject,
    inputs: &NameInputs<'_>,
) -> Result<String, NameDecline> {
    in_domain(project_path, parsed, inputs, Build::Compiling)?;
    let NameInputs {
        files, references, ..
    } = *inputs;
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

/// That `parsed`, the evaluation of the project at `project_path` held to be
/// `build`, is in the derivation's domain as far as every build of the
/// project is: what it reads of the install and of the documents outside
/// it, and its globals and environment ([`NameInputs`]), but not what only
/// a compiling build hands fsc.
fn in_domain(
    project_path: &Path,
    parsed: &ParsedProject,
    inputs: &NameInputs<'_>,
    build: Build,
) -> Result<(), NameDecline> {
    let NameInputs {
        environment,
        globals,
        content,
        ..
    } = *inputs;
    if let Some(cause) = &parsed.hidden_content {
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
    match (build, parsed.is_outer_build()) {
        (Build::Compiling, Some(false)) | (Build::Outer, Some(true)) => {}
        (Build::Compiling, _) => return Err(NameDecline::OuterBuild),
        (Build::Outer, _) => return Err(NameDecline::NotOuterBuild),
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
    // The packages' content files reach fsc only through their build action,
    // and only in a build that compiles: the assets file lists them per
    // framework, and the outer build has none.
    if build == Build::Compiling {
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

    Ok(())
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
