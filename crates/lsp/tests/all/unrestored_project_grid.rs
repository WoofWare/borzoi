//! What borzoi publishes of a project that was never restored, pinned against
//! what MSBuild evaluates once it is (#1473, stage N1).
//!
//! A restore writes `obj/<project>.nuget.g.props` and `.targets`, which
//! `Microsoft.Common.props` and `Microsoft.Common.targets` import through
//! `$(MSBuildProjectExtensionsPath)$(MSBuildProjectFile).*.props` (and
//! `.targets`) when `ImportProjectExtensionProps` (and `…Targets`) is `true`.
//! Through them a package's build files can add a Compile item, a define or a
//! language version. Before a restore, none of that is there, and the
//! evaluation the LSP serves lacks it.
//!
//! The grid crosses a restore state ([`RestoreState`]) with what a package's
//! build file changes ([`PackageChange`]) and which of its build files makes
//! the change ([`Placement`]). No package is installed: the grid writes the
//! two NuGet files itself, as NuGet does (its properties, an absolute
//! `NuGetPackageRoot`, and each import through it), and the package's two
//! build files under that root. Each row pins, on borzoi's side, the Compile
//! order, the defines and the language version the LSP publishes, whether it
//! calls each certain, its deferrals, whether the walk notes a rejection, and
//! how it reads `RestoreSuccess`, `ImportProjectExtensionProps` and
//! `ImportProjectExtensionTargets`; and on MSBuild's side (the condition
//! oracle's `project` and `items` ops, its child under this process's
//! environment, which the workspace's discovery reads too) what the same
//! project evaluates to once restored. The manifest is exact in both
//! directions.
//!
//! With `ImportProjectExtensionProps=false`, MSBuild still imports
//! `nuget.g.targets`, but `NuGetPackageRoot` is set only in the `.props` it
//! skips, so a package's `.targets` is not found either: those rows agree
//! with MSBuild because MSBuild imports nothing of the package, as with
//! NuGet's own files. A project with no SDK that imports
//! `Microsoft.Common.props` and `.targets` itself is walked opaquely, so
//! borzoi declines there, restored or not.
//!
//! Two gates run whether or not the manifest is regenerated:
//!
//! - in every row whose project is restored, borzoi agrees with MSBuild on
//!   what the package contributes to each axis it calls certain (for the
//!   defines, the package's symbol: the SDK's evaluation-time `TRACE` and
//!   `DEBUG` are a gap of their own, [`certain_and_wrong`]);
//! - the rows where an unrestored project is given a certain answer that a
//!   restore would change are exactly [`KNOWN_WRONG`].
//!
//! Four more cells ([`EXTRA_CELLS`]) pin answers later stages must keep: a
//! restored project whose walk met content it could not see, a restored
//! project MSBuild may reject, a project with no SDK and an import the walk
//! cannot follow, and the version an unrestored project with no
//! `<LangVersion>` is parsed at (its SDK compiler's default).
//!
//! Requires the .NET SDK on `PATH`; the Nix devshell provides it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use borzoi::project_deferral::{DefinesUnknown, FoldOutcome, ProjectEvaluation, deferrals};
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::sdk_language::LangVersionDoubt;
use borzoi_msbuild::{InexactUnset, ItemKind, PropertyRead, RejectionCause, RejectionCertainty};
use borzoi_oracle_harness::manifest::{Manifest, check};
use borzoi_verdict::Verdict;

use crate::common::host_fs;

/// The state of the project's restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestoreState {
    /// No `obj` directory at all.
    NoObj,
    /// An `obj` directory holding no NuGet file (as a build that failed
    /// before restoring, or a tool, may leave one).
    ObjWithoutNuget,
    /// A successful restore: both NuGet files, `RestoreSuccess` `True`.
    Restored,
    /// A failed restore: both NuGet files, `RestoreSuccess` `False`, and no
    /// package's build file imported. (What NuGet writes on a failure that
    /// still resolved some packages is not modelled; this is the smallest
    /// failed restore.)
    FailedRestore,
    /// `BaseIntermediateOutputPath` moved by `Directory.Build.props`, and the
    /// restore written there.
    MovedObj,
    /// `ImportProjectExtensionProps` set to `false` by
    /// `Directory.Build.props`, over a successful restore: MSBuild does not
    /// import the NuGet `.props`, but still imports its `.targets`
    /// (`ImportProjectExtensionTargets`).
    ExtensionPropsOff,
    /// A project with no SDK and no import, over a successful restore it never
    /// reads.
    NoSdk,
    /// A project with no SDK that imports `Microsoft.Common.props` and
    /// `Microsoft.Common.targets` itself, over a successful restore.
    CommonImportsRestored,
    /// The same project, never restored (no `obj`).
    CommonImportsNoObj,
}

const STATES: [RestoreState; 9] = [
    RestoreState::NoObj,
    RestoreState::ObjWithoutNuget,
    RestoreState::Restored,
    RestoreState::FailedRestore,
    RestoreState::MovedObj,
    RestoreState::ExtensionPropsOff,
    RestoreState::NoSdk,
    RestoreState::CommonImportsRestored,
    RestoreState::CommonImportsNoObj,
];

impl RestoreState {
    fn tag(self) -> &'static str {
        match self {
            RestoreState::NoObj => "no-obj",
            RestoreState::ObjWithoutNuget => "obj-without-nuget",
            RestoreState::Restored => "restored",
            RestoreState::FailedRestore => "failed-restore",
            RestoreState::MovedObj => "moved-obj",
            RestoreState::ExtensionPropsOff => "extension-props-off",
            RestoreState::NoSdk => "no-sdk",
            RestoreState::CommonImportsRestored => "common-imports-restored",
            RestoreState::CommonImportsNoObj => "common-imports-no-obj",
        }
    }

    /// Whether the project as it stands is the restored project, so that
    /// borzoi's certain answers must be MSBuild's on it.
    fn restored(self) -> bool {
        match self {
            RestoreState::Restored
            | RestoreState::MovedObj
            | RestoreState::ExtensionPropsOff
            | RestoreState::NoSdk
            | RestoreState::CommonImportsRestored => true,
            RestoreState::NoObj
            | RestoreState::ObjWithoutNuget
            | RestoreState::FailedRestore
            | RestoreState::CommonImportsNoObj => false,
        }
    }

    /// How the project reaches MSBuild's common imports.
    fn imports(self) -> Imports {
        match self {
            RestoreState::NoSdk => Imports::None,
            RestoreState::CommonImportsRestored | RestoreState::CommonImportsNoObj => {
                Imports::Common
            }
            _ => Imports::Sdk,
        }
    }

    /// The `Directory.Build.props` the state needs, if any.
    fn directory_build_props(self) -> Option<&'static str> {
        match self {
            RestoreState::MovedObj => Some(
                "<Project><PropertyGroup>\
                 <BaseIntermediateOutputPath>$(MSBuildThisFileDirectory)build/obj/</BaseIntermediateOutputPath>\
                 </PropertyGroup></Project>",
            ),
            RestoreState::ExtensionPropsOff => Some(
                "<Project><PropertyGroup>\
                 <ImportProjectExtensionProps>false</ImportProjectExtensionProps>\
                 </PropertyGroup></Project>",
            ),
            _ => None,
        }
    }

    /// The directory a restore of the project writes its NuGet files to,
    /// relative to the project's.
    fn extensions_dir(self) -> &'static str {
        match self {
            RestoreState::MovedObj => "build/obj",
            _ => "obj",
        }
    }
}

/// How a project reaches `Microsoft.Common.props` and `.targets`, which import
/// NuGet's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Imports {
    /// Through `Sdk="Microsoft.NET.Sdk"`.
    Sdk,
    /// Not at all.
    None,
    /// Through its own `<Import>`s of the two.
    Common,
}

/// Which of the package's build files makes the change: `build/<id>.props`,
/// which `nuget.g.props` imports, or `build/<id>.targets`, which
/// `nuget.g.targets` imports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    Props,
    Targets,
}

const PLACEMENTS: [Placement; 2] = [Placement::Props, Placement::Targets];

impl Placement {
    fn tag(self) -> &'static str {
        match self {
            Placement::Props => "props",
            Placement::Targets => "targets",
        }
    }
}

/// What the package's build file changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackageChange {
    /// Adds a Compile item, `FromPackage.fs`.
    Compile,
    /// Appends `FROM_PACKAGE` to `DefineConstants`.
    Define,
    /// Sets `LangVersion` to `9.0`, a version the SDK's compiler checks at
    /// that is not its default.
    LangVersion,
    /// Nothing.
    Nothing,
}

const CHANGES: [PackageChange; 4] = [
    PackageChange::Compile,
    PackageChange::Define,
    PackageChange::LangVersion,
    PackageChange::Nothing,
];

impl PackageChange {
    fn tag(self) -> &'static str {
        match self {
            PackageChange::Compile => "compile",
            PackageChange::Define => "define",
            PackageChange::LangVersion => "langversion",
            PackageChange::Nothing => "nothing",
        }
    }

    /// The body of the package build file that makes the change.
    fn body(self) -> &'static str {
        match self {
            PackageChange::Compile => {
                "<ItemGroup><Compile Include=\"$(MSBuildProjectDirectory)/FromPackage.fs\" /></ItemGroup>"
            }
            PackageChange::Define => {
                "<PropertyGroup><DefineConstants>$(DefineConstants);FROM_PACKAGE</DefineConstants></PropertyGroup>"
            }
            PackageChange::LangVersion => {
                "<PropertyGroup><LangVersion>9.0</LangVersion></PropertyGroup>"
            }
            PackageChange::Nothing => "",
        }
    }
}

/// The rows (`state change placement axis`) where an unrestored project is
/// given a certain answer, on the axis named, that a restore would change:
/// every unrestored SDK state crossed with every change a package makes, from
/// either build file. (The unrestored no-SDK project with explicit imports
/// declines, as the walk enters them opaquely.) The walk reads
/// `RestoreSuccess` exactly in each of them (unset, or `"False"`) and
/// `ImportProjectExtensionProps` as exactly `"true"`, which is what lets a
/// later stage decline them.
const KNOWN_WRONG: &[&str] = &[
    "no-obj compile props compile",
    "no-obj compile targets compile",
    "no-obj define props defines",
    "no-obj define targets defines",
    "no-obj langversion props langversion",
    "no-obj langversion targets langversion",
    "obj-without-nuget compile props compile",
    "obj-without-nuget compile targets compile",
    "obj-without-nuget define props defines",
    "obj-without-nuget define targets defines",
    "obj-without-nuget langversion props langversion",
    "obj-without-nuget langversion targets langversion",
    "failed-restore compile props compile",
    "failed-restore compile targets compile",
    "failed-restore define props defines",
    "failed-restore define targets defines",
    "failed-restore langversion props langversion",
    "failed-restore langversion targets langversion",
];

/// A cell beyond the grid, which later stages must keep answering as today.
#[derive(Debug, Clone, Copy)]
struct ExtraCell {
    tag: &'static str,
    state: RestoreState,
    /// Extra text for the project body, after its Compile items.
    body: &'static str,
    /// Files to write beside the project.
    files: &'static [(&'static str, &'static str)],
}

/// An import of `Extra.props` under a gate the walk cannot decide (a property
/// computed by a function it does not model), which MSBuild takes: the walk
/// latches opaque past it.
///
/// In an SDK project the two "restored" cells below cannot be told apart by
/// their verdicts alone: content the walk cannot see leaves the SDK's later
/// `$(WebPublishProfileFile)` import undecided, which MSBuild may reject, and
/// a possible rejection always hides content (`ParsedProject::rejection`).
/// They differ in their cause: an existing file, and a missing one.
const UNDECIDED_IMPORT_OF_EXTRA: &str = "<PropertyGroup><Unmodelled>$([System.String]::Copy('x'))</Unmodelled></PropertyGroup>\
     <Import Project=\"Extra.props\" Condition=\"'$(Unmodelled)' == 'x'\" />";

const EXTRA_CELLS: &[ExtraCell] = &[
    ExtraCell {
        tag: "restored-hidden-content",
        state: RestoreState::Restored,
        body: UNDECIDED_IMPORT_OF_EXTRA,
        files: &[("Extra.props", "<Project />")],
    },
    // An undecided import of a file that is not there: MSBuild rejects the
    // project if the gate holds. Here it does not, so MSBuild evaluates it.
    ExtraCell {
        tag: "restored-may-be-rejected",
        state: RestoreState::Restored,
        body: "<PropertyGroup><Unmodelled>$([System.String]::Copy('x'))</Unmodelled></PropertyGroup>\
               <Import Project=\"Missing.props\" Condition=\"'$(Unmodelled)' == 'y'\" />",
        files: &[],
    },
    ExtraCell {
        tag: "no-sdk-unfollowable-import",
        state: RestoreState::NoSdk,
        body: UNDECIDED_IMPORT_OF_EXTRA,
        files: &[("Extra.props", "<Project />")],
    },
    // No `<LangVersion>` anywhere and no restore: the version the files parse
    // at is the SDK compiler's default.
    ExtraCell {
        tag: "unrestored-default-langversion",
        state: RestoreState::NoObj,
        body: "",
        files: &[],
    },
];

const PROJECT: &str = "App.fsproj";

/// The project document for a state, with `body` after its Compile items.
fn project_xml(state: RestoreState, body: &str) -> String {
    let (sdk, common_props, common_targets) = match state.imports() {
        Imports::Sdk => (" Sdk=\"Microsoft.NET.Sdk\"", "", ""),
        Imports::None => ("", "", ""),
        Imports::Common => (
            "",
            "\n  <Import Project=\"$(MSBuildExtensionsPath)/$(MSBuildToolsVersion)/Microsoft.Common.props\" />",
            "\n  <Import Project=\"$(MSBuildToolsPath)/Microsoft.Common.targets\" />",
        ),
    };
    format!(
        "<Project{sdk}>{common_props}\n  <PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>\n  \
         <ItemGroup><Compile Include=\"A.fs\" /></ItemGroup>\n  {body}{common_targets}\n</Project>\n"
    )
}

/// The package's id and version, as its folder under the package root.
const PACKAGE_DIR: &str = "pkg/1.0.0";

/// Write the two NuGet files of a restore into `dir`, as NuGet writes them:
/// its properties (`RestoreSuccess` among them, `True` if `success`) and its
/// imports each under `'$(ExcludeRestorePackageImports)' != 'true'`, the
/// package root an absolute path, and a successful restore importing the
/// package's `build/Pkg.props` and `build/Pkg.targets` through
/// `$(NuGetPackageRoot)`. A failed one imports neither. The package itself is
/// written under `packages`, with `change` in the build file `placement`
/// names.
fn write_restore(
    dir: &Path,
    packages: &Path,
    change: PackageChange,
    placement: Placement,
    success: bool,
) {
    std::fs::create_dir_all(dir).unwrap();
    let import = |extension: &str| {
        if success {
            format!(
                "<ImportGroup Condition=\" '$(ExcludeRestorePackageImports)' != 'true' \">\n\
                 \x20 <Import Project=\"$(NuGetPackageRoot){PACKAGE_DIR}/build/Pkg.{extension}\" \
                 Condition=\"Exists('$(NuGetPackageRoot){PACKAGE_DIR}/build/Pkg.{extension}')\" />\n\
                 </ImportGroup>"
            )
        } else {
            String::new()
        }
    };
    let success_text = if success { "True" } else { "False" };
    let root = format!("{}/", packages.display());
    std::fs::write(
        dir.join(format!("{PROJECT}.nuget.g.props")),
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"no\"?>\n\
             <Project ToolsVersion=\"14.0\" xmlns=\"http://schemas.microsoft.com/developer/msbuild/2003\">\n\
             <PropertyGroup Condition=\" '$(ExcludeRestorePackageImports)' != 'true' \">\n\
             \x20 <RestoreSuccess Condition=\" '$(RestoreSuccess)' == '' \">{success_text}</RestoreSuccess>\n\
             \x20 <RestoreTool Condition=\" '$(RestoreTool)' == '' \">NuGet</RestoreTool>\n\
             \x20 <ProjectAssetsFile Condition=\" '$(ProjectAssetsFile)' == '' \">$(MSBuildThisFileDirectory)project.assets.json</ProjectAssetsFile>\n\
             \x20 <NuGetPackageRoot Condition=\" '$(NuGetPackageRoot)' == '' \">{root}</NuGetPackageRoot>\n\
             \x20 <NuGetPackageFolders Condition=\" '$(NuGetPackageFolders)' == '' \">{root}</NuGetPackageFolders>\n\
             \x20 <NuGetProjectStyle Condition=\" '$(NuGetProjectStyle)' == '' \">PackageReference</NuGetProjectStyle>\n\
             </PropertyGroup>\n{}\n</Project>\n",
            import("props")
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join(format!("{PROJECT}.nuget.g.targets")),
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"no\"?>\n\
             <Project xmlns=\"http://schemas.microsoft.com/developer/msbuild/2003\">\n{}\n</Project>\n",
            import("targets")
        ),
    )
    .unwrap();
    let build = packages.join(PACKAGE_DIR).join("build");
    std::fs::create_dir_all(&build).unwrap();
    let (props, targets) = match placement {
        Placement::Props => (change.body(), ""),
        Placement::Targets => ("", change.body()),
    };
    std::fs::write(
        build.join("Pkg.props"),
        format!("<Project>{props}</Project>\n"),
    )
    .unwrap();
    std::fs::write(
        build.join("Pkg.targets"),
        format!("<Project>{targets}</Project>\n"),
    )
    .unwrap();
}

/// Write the project of `state` and `change` under `root`, restored if
/// `restored` and as `state` leaves it otherwise, and return its path.
fn write_fixture(
    root: &Path,
    state: RestoreState,
    change: PackageChange,
    placement: Placement,
    body: &str,
    files: &[(&str, &str)],
    restored: bool,
) -> PathBuf {
    std::fs::create_dir_all(root).unwrap();
    let fsproj = root.join(PROJECT);
    std::fs::write(&fsproj, project_xml(state, body)).unwrap();
    std::fs::write(root.join("A.fs"), "module A\n").unwrap();
    std::fs::write(root.join("FromPackage.fs"), "module FromPackage\n").unwrap();
    for (name, text) in files {
        std::fs::write(root.join(name), text).unwrap();
    }
    if let Some(props) = state.directory_build_props() {
        std::fs::write(root.join("Directory.Build.props"), props).unwrap();
    }
    let extensions = root.join(state.extensions_dir());
    let packages = root.join("packages");
    match (state, restored) {
        (_, true) => write_restore(&extensions, &packages, change, placement, true),
        (RestoreState::NoObj | RestoreState::CommonImportsNoObj, false) => {}
        (RestoreState::ObjWithoutNuget, false) => {
            std::fs::create_dir_all(&extensions).unwrap();
        }
        (RestoreState::FailedRestore, false) => {
            write_restore(&extensions, &packages, change, placement, false)
        }
        (_, false) => unreachable!("{state:?} is a restored state"),
    }
    fsproj
}

/// A property read as the manifest spells it: the value, or the kind of
/// read and the variant of its cause.
fn read_text(read: &PropertyRead) -> String {
    match read {
        PropertyRead::Value(value) => format!("{value:?}"),
        PropertyRead::Unset => "unset".to_string(),
        PropertyRead::UnsetInexact(InexactUnset::Opaque(cause)) => {
            format!("unset-inexact:Opaque:{}", variant(cause))
        }
        PropertyRead::UnsetInexact(why) => format!("unset-inexact:{}", variant(why)),
        PropertyRead::Untrusted(cause) => format!("untrusted:{}", variant(cause)),
    }
}

/// The name of an enum value's variant, without its payload (which can hold
/// paths).
fn variant(value: &impl std::fmt::Debug) -> String {
    format!("{value:?}")
        .split(['(', ' ', '{'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// What borzoi publishes of one project.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Published {
    /// The Compile items in order, by file name, and whether the set is
    /// certain.
    compile: Vec<String>,
    compile_certain: bool,
    /// The served defines, or why they are unknown.
    defines: Verdict<Vec<String>, String>,
    /// The evaluated `<LangVersion>` text, the version the files parse at,
    /// and the doubt over it, if any.
    lang_version: Option<String>,
    parse_version: String,
    lang_doubt: Option<String>,
    restore_success: String,
    import_extension_props: String,
    import_extension_targets: String,
    /// Whether the walk claims MSBuild rejects the project, or may, and the
    /// first construct it names.
    rejection: String,
    /// Why the walk met content it could not see, if it did.
    hidden: String,
    deferrals: Vec<String>,
}

fn published(fsproj: &Path, root: &Path) -> Published {
    // The process's environment, which the oracle's child runs under too.
    let mut workspace = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
    let selection = workspace.lang_version_selection(fsproj);
    let parsed = workspace
        .project(fsproj)
        .unwrap_or_else(|| panic!("{}: the project must evaluate", fsproj.display()));
    #[expect(
        clippy::disallowed_methods,
        reason = "the grid pins the evaluator's own Compile list and its certainty, \
                  whatever build the LSP serves"
    )]
    let (walked, compile_certain) = (
        parsed.best_guess().compile_items,
        matches!(parsed.compile_items(), borzoi_verdict::Verdict::Certain(_)),
    );
    let compile = walked
        .iter()
        .filter(|item| item.kind == ItemKind::Compile)
        .map(|item| relative(&item.include, root))
        .collect();
    let lang_version = parsed.lang_version.clone();
    let lang_doubt = LangVersionDoubt::of(parsed, &selection).map(|doubt| match doubt {
        LangVersionDoubt::Provenance(cause) => format!("provenance:{}", variant(&cause)),
        LangVersionDoubt::Refused(refusal) => format!("refused {}", refusal.code()),
        LangVersionDoubt::FeatureSwitch(_) => "feature-switch".to_string(),
    });
    let restore_success = read_text(&parsed.property("RestoreSuccess"));
    let import_extension_props = read_text(&parsed.property("ImportProjectExtensionProps"));
    let import_extension_targets = read_text(&parsed.property("ImportProjectExtensionTargets"));
    let rejection = match &parsed.rejection {
        None => "none".to_string(),
        Some(rejection) => {
            let certainty = match rejection.certainty {
                RejectionCertainty::Certain => "certain",
                RejectionCertainty::Possible => "possible",
            };
            let cause = match &rejection.cause {
                RejectionCause::Import { project, .. } => format!(
                    "Import({})",
                    Path::new(project).file_name().map_or_else(
                        || project.clone(),
                        |name| name.to_string_lossy().into_owned()
                    )
                ),
                other => variant(other),
            };
            format!("{certainty}:{cause}")
        }
    };
    let hidden = parsed
        .hidden_content
        .as_ref()
        .map_or_else(|| "none".to_string(), variant);
    let evaluation = workspace.project_evaluation(fsproj);
    let ProjectEvaluation::Evaluated { defines, .. } = evaluation else {
        panic!("{}: the project must evaluate", fsproj.display())
    };
    let defines = match defines {
        Verdict::Certain(defines) => Verdict::Certain(defines.to_vec()),
        Verdict::Unknown(DefinesUnknown::Evaluation(causes)) => Verdict::Unknown(format!(
            "evaluation({})",
            causes
                .iter()
                .map(|cause| variant(&cause.kind))
                .collect::<Vec<_>>()
                .join(",")
        )),
        Verdict::Unknown(DefinesUnknown::InnerBuildDiscarded) => {
            Verdict::Unknown("inner-build-discarded".to_string())
        }
    };
    let deferrals = deferrals(evaluation, FoldOutcome::Unknown)
        .iter()
        .map(|deferral| format!("{:?}", deferral.capability()))
        .collect();
    Published {
        compile,
        compile_certain,
        defines,
        lang_version,
        parse_version: selection.version.to_string(),
        lang_doubt,
        restore_success,
        import_extension_props,
        import_extension_targets,
        rejection,
        hidden,
        deferrals,
    }
}

fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.display().to_string())
}

/// What MSBuild evaluates of the restored project, or `None` where it
/// rejects it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Evaluated {
    compile: Vec<String>,
    defines: Vec<String>,
    lang_version: Option<String>,
}

fn split_defines(text: &str) -> Vec<String> {
    text.split(';')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .collect()
}

fn evaluated(
    oracle: &mut crate::common::SdkOracle,
    fsproj: &Path,
    root: &Path,
) -> Option<Evaluated> {
    let xml = host_fs::read_to_string(fsproj).unwrap();
    let values = oracle.project_values(&xml, fsproj, &["DefineConstants", "LangVersion"], &[])?;
    let compile = oracle
        .items(&xml, fsproj, "Compile", &[])
        .expect("MSBuild rejects the items' evaluation of a project it evaluated")
        .iter()
        .map(|item| relative(Path::new(item), root))
        .collect();
    let lang = values["LangVersion"].clone();
    Some(Evaluated {
        compile,
        defines: split_defines(&values["DefineConstants"]),
        lang_version: (!lang.is_empty()).then_some(lang),
    })
}

/// The symbol a package's build file defines in this grid.
const PACKAGE_SYMBOL: &str = "FROM_PACKAGE";

/// The axes on which borzoi is certain and MSBuild, once restored, disagrees
/// (or rejects the project, so has no value to agree with).
///
/// The defines axis compares only [`PACKAGE_SYMBOL`]: at evaluation time
/// MSBuild's `DefineConstants` also holds the SDK's `TRACE` and `DEBUG`, which
/// the served defines lack in every SDK project, restored or not
/// (`docs/sdk-implicit-defines-plan.md`). Both whole lists are in the
/// manifest.
fn certain_and_wrong(published: &Published, evaluated: Option<&Evaluated>) -> Vec<&'static str> {
    let mut wrong = Vec::new();
    let compile = evaluated.map(|e| &e.compile);
    if published.compile_certain && compile != Some(&published.compile) {
        wrong.push("compile");
    }
    if let Verdict::Certain(defines) = &published.defines {
        let ours = defines.iter().any(|d| d == PACKAGE_SYMBOL);
        let theirs = evaluated.map(|e| e.defines.iter().any(|d| d == PACKAGE_SYMBOL));
        if theirs != Some(ours) {
            wrong.push("defines");
        }
    }
    let lang = evaluated.map(|e| &e.lang_version);
    if published.lang_doubt.is_none() && lang != Some(&published.lang_version) {
        wrong.push("langversion");
    }
    wrong
}

fn row_text(published: &Published, evaluated: Option<&Evaluated>) -> String {
    let mut text = String::new();
    let certainty = |certain: bool| if certain { "certain" } else { "unknown" };
    write!(
        text,
        "compile={}[{}] ",
        certainty(published.compile_certain),
        published.compile.join(",")
    )
    .unwrap();
    match &published.defines {
        Verdict::Certain(defines) => write!(text, "defines=certain[{}] ", defines.join(",")),
        Verdict::Unknown(why) => write!(text, "defines=unknown:{why} "),
    }
    .unwrap();
    write!(
        text,
        "lang={}:{:?} parse={} restore_success={} import_ext_props={} import_ext_targets={} rejection={} hidden={} deferrals=[{}] | ",
        published.lang_doubt.as_deref().unwrap_or("certain"),
        published.lang_version,
        published.parse_version,
        published.restore_success,
        published.import_extension_props,
        published.import_extension_targets,
        published.rejection,
        published.hidden,
        published.deferrals.join(","),
    )
    .unwrap();
    match evaluated {
        Some(evaluated) => write!(
            text,
            "msbuild compile=[{}] defines=[{}] lang={:?}",
            evaluated.compile.join(","),
            evaluated.defines.join(","),
            evaluated.lang_version,
        ),
        None => write!(text, "msbuild rejects"),
    }
    .unwrap();
    text
}

#[test]
fn unrestored_project_grid() {
    let scratch = tempfile::TempDir::new().unwrap();
    // MSBuild runs under this process's environment, as the workspace's
    // discovery reads it (`SdkDiscoveryEnv::from_process_env`).
    let mut oracle = crate::common::SdkOracle::spawn_in(&std::env::vars_os().collect());

    let mut rows = Vec::new();
    let mut restored_wrong = Vec::new();
    let mut unrestored_wrong = Vec::new();

    // Each cell: its key, and the extra cell it is (a grid cell is an extra
    // cell with no body and no files).
    let mut cells: Vec<(String, ExtraCell, PackageChange, Placement)> = Vec::new();
    for state in STATES {
        for change in CHANGES {
            let cell = ExtraCell {
                tag: "",
                state,
                body: "",
                files: &[],
            };
            if change == PackageChange::Nothing {
                let key = format!("{} {}", state.tag(), change.tag());
                cells.push((key, cell, change, Placement::Props));
                continue;
            }
            for placement in PLACEMENTS {
                let key = format!("{} {} {}", state.tag(), change.tag(), placement.tag());
                cells.push((key, cell, change, placement));
            }
        }
    }
    for &cell in EXTRA_CELLS {
        let key = cell.tag.to_string();
        cells.push((key, cell, PackageChange::Nothing, Placement::Props));
    }

    for (index, (key, cell, change, placement)) in cells.into_iter().enumerate() {
        let ExtraCell {
            state, body, files, ..
        } = cell;
        let as_is_root = scratch.path().join(format!("{index}-as-is"));
        let as_is = write_fixture(
            &as_is_root,
            state,
            change,
            placement,
            body,
            files,
            state.restored(),
        );
        let restored_root = scratch.path().join(format!("{index}-restored"));
        let restored = write_fixture(&restored_root, state, change, placement, body, files, true);

        let published = published(&as_is, &as_is_root);
        let evaluated = evaluated(&mut oracle, &restored, &restored_root);
        let wrong = certain_and_wrong(&published, evaluated.as_ref());
        for axis in &wrong {
            let entry = format!("{key} {axis}");
            if state.restored() {
                restored_wrong.push(entry);
            } else {
                unrestored_wrong.push(entry);
            }
        }
        let text = row_text(&published, evaluated.as_ref());
        println!("{key}\t{text}");
        rows.push((key, text));
    }

    assert!(
        restored_wrong.is_empty(),
        "a restored project's certain answer is not MSBuild's:\n{}",
        restored_wrong.join("\n")
    );
    let known: Vec<String> = KNOWN_WRONG.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        unrestored_wrong, known,
        "the unrestored rows given a certain answer a restore changes moved; \
         KNOWN_WRONG must list exactly them"
    );

    let manifest = Manifest::from_keyed(rows).unwrap_or_else(|e| panic!("manifest: {e}"));
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/unrestored_project_grid.txt"),
        &manifest,
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --test all \
         unrestored_project_grid::",
    );
}
