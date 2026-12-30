//! Read and write the dependency graph that MSBuild gives NuGet for a restore.
//!
//! MSBuild lists the projects to restore and the dependencies of each target
//! framework in a JSON file called a *dependency graph spec* (often
//! `obj/<project>.nuget.dgspec.json`). Choose an entry point according to
//! what you already have.
//!
//! - Given the JSON text, call [`parse_dgspec`] to get a [`DependencyGraphSpec`].
//! - Given the MSBuild items for `WriteRestoreGraphTask`, call
//!   [`write_restore_graph`] to get both the JSON text and the parsed graph.
//! - Given a parsed graph, call [`resolve_dgspec`] to find the package versions
//!   that an offline restore would select for one project.
//!
//! Parsing can succeed even if resolution fails. For example, a project can
//! request a package version that isn't installed. Parsing tells you what
//! the project requested without checking the packages folder.
//!
//! Each function returns an error if Borzoi can't reproduce NuGet's answer.
//! NuGet itself may still accept the input.

mod environment;
mod json;
mod log_code;
pub(crate) mod nuspec;
mod resolve;
mod restore_items;
#[cfg(test)]
mod xml_nesting_pump;

pub use environment::{
    EnvironmentDecline, EnvironmentVariable, INERT_ENVIRONMENT_VARIABLES, environment_variable,
};
pub use json::JsonKind;
pub use log_code::NuGetLogCode;
pub use nuspec::{DESCRIPTIVE_ELEMENTS, NuspecDecline, nuspec_is_admitted};
pub use resolve::{
    DgSpecResolveDecline, NuGetIdentity, PackageMetadataDecline, ResolvedFramework,
    UnmodelledField, resolve_dgspec, verified_nuget_identities,
};
pub use restore_items::{
    RestoreGraphFile, RestoreGraphItem, RestoreItemsDecline, write_restore_graph,
};

use json::Json;

use crate::{
    FrameworkParseError, NuGetFramework, NuGetVersion, PackageId, PackageIdParseError,
    RangeParseError, VersionParseError, VersionRange,
};

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;

/// The projects NuGet knows about and which ones it should restore.
#[derive(Debug, Clone)]
pub struct DependencyGraphSpec {
    /// Unique names of the projects to restore, in document order. A name
    /// can appear here even when [`Self::projects`] has no matching entry.
    pub restore: Vec<String>,
    /// All projects in document order, including referenced projects.
    /// Look up each project's name in [`ProjectRestoreMetadata::project_unique_name`].
    pub projects: Vec<PackageSpec>,
}

/// One project. [`Self::restore`] gives its name, path and restore settings.
/// [`Self::frameworks`] lists the dependencies for each target framework.
#[derive(Debug, Clone)]
pub struct PackageSpec {
    /// The project's package version. Defaults to `1.0.0`.
    pub version: NuGetVersion,
    /// True if the document omitted `version`. An explicit `1.0.0` gives `false`.
    pub is_default_version: bool,
    pub restore: ProjectRestoreMetadata,
    pub frameworks: Vec<TargetFrameworkInformation>,
}

/// The settings and project references in a project's `restore` object.
///
/// When NuGet supports a property that Borzoi doesn't recognise, the parser
/// accepts the document only if that property is absent.
#[derive(Debug, Clone)]
pub struct ProjectRestoreMetadata {
    /// The key that identifies this project in [`DependencyGraphSpec::projects`],
    /// usually the absolute path to the project file.
    pub project_unique_name: String,
    pub project_name: Option<String>,
    pub project_path: Option<String>,
    pub output_path: Option<String>,
    /// The global packages folder from which [`resolve_dgspec`] reads packages.
    pub packages_path: Option<String>,
    /// Package sources in document order. NuGet uses each source as its own name.
    pub sources: Vec<String>,
    /// Fallback package folders in document order.
    pub fallback_folders: Vec<String>,
    pub config_file_paths: Vec<String>,
    /// Project references for each target. See [`PackageSpec::frameworks`]
    /// for the packages each target needs.
    pub frameworks: Vec<RestoreFrameworkInfo>,
    /// Target names as listed by the project, for example `net8.0` and `net10.0`.
    pub original_target_frameworks: Vec<String>,
    pub cross_targeting: bool,
    pub skip_content_file_write: bool,
    pub warning_properties: WarningProperties,
    pub restore_lock_properties: RestoreLockProperties,
    pub central_package_versions_enabled: bool,
    pub central_package_transitive_pinning_enabled: bool,
    /// `None` when the document has no `restoreAuditProperties`.
    pub restore_audit_properties: Option<RestoreAuditProperties>,
    pub sdk_analysis_level: Option<NuGetVersion>,
    /// Defaults to `true` if the document omits `UsingMicrosoftNETSdk`.
    pub using_microsoft_net_sdk: bool,
}

/// The projects referenced when building for one target framework.
#[derive(Debug, Clone)]
pub struct RestoreFrameworkInfo {
    /// The explicit `targetAlias`, or the empty string if the field is absent.
    pub target_alias: String,
    /// The framework named by `framework`, or by the enclosing JSON key if
    /// that field is absent. [`parse_dgspec`] rejects unsupported frameworks.
    pub framework: NuGetFramework,
    pub project_references: Vec<ProjectRestoreReference>,
}

/// A `ProjectReference` and the settings that control which assets it shares.
#[derive(Debug, Clone)]
pub struct ProjectRestoreReference {
    /// The key that identifies this project in [`DependencyGraphSpec::projects`],
    /// usually the absolute path to the project file.
    pub project_unique_name: String,
    pub project_path: Option<String>,
    pub include_assets: LibraryIncludeFlags,
    pub exclude_assets: LibraryIncludeFlags,
    pub private_assets: LibraryIncludeFlags,
}

/// How NuGet handles warnings across the project. Each set lists warning
/// codes in ascending order.
#[derive(Debug, Clone, Default)]
pub struct WarningProperties {
    pub all_warnings_as_errors: bool,
    pub warnings_as_errors: BTreeSet<NuGetLogCode>,
    pub no_warn: BTreeSet<NuGetLogCode>,
    pub warnings_not_as_errors: BTreeSet<NuGetLogCode>,
}

/// Settings that control whether NuGet reads or writes a package lock file.
#[derive(Debug, Clone, Default)]
pub struct RestoreLockProperties {
    pub restore_packages_with_lock_file: Option<String>,
    pub nuget_lock_file_path: Option<String>,
    pub restore_locked_mode: bool,
}

/// Settings that control which package vulnerabilities NuGet reports.
#[derive(Debug, Clone)]
pub struct RestoreAuditProperties {
    pub enable_audit: Option<String>,
    pub audit_level: Option<String>,
    pub audit_mode: Option<String>,
    /// Advisory URLs in document order. An empty or absent object gives `None`.
    pub suppressed_advisories: Option<Vec<String>>,
}

/// What the project needs when building for a particular target framework.
#[derive(Debug, Clone)]
pub struct TargetFrameworkInformation {
    /// The explicit `targetAlias`, or the empty string if the field is absent.
    pub target_alias: String,
    /// The framework named by `framework`, or by the enclosing JSON key if
    /// that field is absent. [`parse_dgspec`] rejects unsupported frameworks.
    pub framework: NuGetFramework,
    pub dependencies: Vec<LibraryDependency>,
    /// Other frameworks to try for dependencies or assets, in order.
    pub imports: Vec<NuGetFramework>,
    /// Whether `imports` uses the `AssetTargetFallback` rules.
    pub asset_target_fallback: bool,
    pub warn: bool,
    /// One entry per package to download, in document order. An entry can
    /// request several versions of the same package.
    pub download_dependencies: Vec<DownloadDependency>,
    pub central_package_versions: Vec<PackageRangeEntry>,
    pub framework_references: Vec<FrameworkReference>,
    /// Packages NuGet can omit from the project's transitive dependencies.
    pub packages_to_prune: Vec<PackageRangeEntry>,
    pub runtime_identifier_graph_path: Option<String>,
}

/// A dependency that the project requests directly for one target framework.
#[derive(Debug, Clone)]
pub struct LibraryDependency {
    pub id: PackageId,
    pub range: VersionRange,
    pub target: LibraryDependencyTarget,
    /// The assets to include after removing any that `exclude` names.
    pub include: LibraryIncludeFlags,
    /// Assets to keep private when another project references this one.
    pub suppress_parent: LibraryIncludeFlags,
    /// Warning codes suppressed for this dependency, in document order.
    pub no_warn: Vec<NuGetLogCode>,
    pub auto_referenced: bool,
    pub version_centrally_managed: bool,
    pub generate_path_property: bool,
    pub aliases: Option<String>,
    pub version_override: Option<VersionRange>,
}

/// A `PackageDownload` requests one or more versions of a package without
/// adding a reference to it. For example, a project might need to download
/// a targeting pack before it can build.
#[derive(Debug, Clone)]
pub struct DownloadDependency {
    pub id: PackageId,
    /// Version ranges in document order. For example, `[1.0.0];[2.0.0]`
    /// requests two downloads. An empty list requests none.
    pub ranges: Vec<VersionRange>,
}

/// The version range for a centrally managed package or a package to prune.
#[derive(Debug, Clone)]
pub struct PackageRangeEntry {
    pub id: PackageId,
    pub range: VersionRange,
}

/// A shared framework the project uses, such as `Microsoft.AspNetCore.App`.
#[derive(Debug, Clone)]
pub struct FrameworkReference {
    pub name: String,
    pub private_assets: FrameworkDependencyFlags,
}

/// Which kinds of assets a dependency supplies. In any flags field, the
/// name `BuildTransitive` sets both [`Self::BUILD_TRANSITIVE`] and [`Self::BUILD`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LibraryIncludeFlags(u8);

impl LibraryIncludeFlags {
    pub const NONE: LibraryIncludeFlags = LibraryIncludeFlags(0);
    pub const RUNTIME: LibraryIncludeFlags = LibraryIncludeFlags(1);
    pub const COMPILE: LibraryIncludeFlags = LibraryIncludeFlags(2);
    pub const BUILD: LibraryIncludeFlags = LibraryIncludeFlags(4);
    pub const NATIVE: LibraryIncludeFlags = LibraryIncludeFlags(8);
    pub const CONTENT_FILES: LibraryIncludeFlags = LibraryIncludeFlags(16);
    pub const ANALYZERS: LibraryIncludeFlags = LibraryIncludeFlags(32);
    pub const BUILD_TRANSITIVE: LibraryIncludeFlags = LibraryIncludeFlags(64);
    pub const ALL: LibraryIncludeFlags = LibraryIncludeFlags(127);
    /// By default a dependency's build files, content files and analyzers
    /// stay private to the project.
    pub const DEFAULT_SUPPRESS_PARENT: LibraryIncludeFlags =
        LibraryIncludeFlags(Self::BUILD.0 | Self::CONTENT_FILES.0 | Self::ANALYZERS.0);

    /// Return NuGet's numeric bit mask for these flags.
    pub fn bits(self) -> u8 {
        self.0
    }

    fn union(self, other: LibraryIncludeFlags) -> LibraryIncludeFlags {
        LibraryIncludeFlags(self.0 | other.0)
    }

    fn without(self, other: LibraryIncludeFlags) -> LibraryIncludeFlags {
        LibraryIncludeFlags(self.0 & !other.0)
    }

    /// The flags the name `token` stands for, compared ignoring ASCII case.
    /// `BuildTransitive` stands for itself *and* `Build`, in every flags field
    /// (so excluding it excludes both).
    fn named(token: &str) -> Option<LibraryIncludeFlags> {
        const NAMES: &[(&str, LibraryIncludeFlags)] = &[
            ("None", LibraryIncludeFlags::NONE),
            ("Runtime", LibraryIncludeFlags::RUNTIME),
            ("Compile", LibraryIncludeFlags::COMPILE),
            ("Build", LibraryIncludeFlags::BUILD),
            ("Native", LibraryIncludeFlags::NATIVE),
            ("ContentFiles", LibraryIncludeFlags::CONTENT_FILES),
            ("Analyzers", LibraryIncludeFlags::ANALYZERS),
            (
                "BuildTransitive",
                LibraryIncludeFlags(
                    LibraryIncludeFlags::BUILD_TRANSITIVE.0 | LibraryIncludeFlags::BUILD.0,
                ),
            ),
            ("All", LibraryIncludeFlags::ALL),
        ];
        NAMES
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(token))
            .map(|&(_, flags)| flags)
    }
}

/// Which kinds of library can satisfy a dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LibraryDependencyTarget(u8);

impl LibraryDependencyTarget {
    pub const PACKAGE: LibraryDependencyTarget = LibraryDependencyTarget(1);
    pub const PROJECT: LibraryDependencyTarget = LibraryDependencyTarget(2);
    /// The default when a dependency omits `target`. NuGet allows a package,
    /// a project, an external project, an assembly or a Windows metadata file.
    /// The mask leaves out `Reference`.
    pub const UNSPECIFIED: LibraryDependencyTarget = LibraryDependencyTarget(47);

    /// Return NuGet's numeric bit mask for these flags.
    pub fn bits(self) -> u8 {
        self.0
    }
}

/// NuGet's asset flags for a framework reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameworkDependencyFlags(u16);

impl FrameworkDependencyFlags {
    pub const NONE: FrameworkDependencyFlags = FrameworkDependencyFlags(0);
    pub const ALL: FrameworkDependencyFlags = FrameworkDependencyFlags(65535);

    /// Return NuGet's numeric bit mask for these flags.
    pub fn bits(self) -> u16 {
        self.0
    }
}

/// The location of a value in the spec. For example, `$["projects"]["App"]`
/// identifies the project whose unique name is `App`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JsonPath(Vec<PathSegment>);

/// One step from the document root to a JSON value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathSegment {
    Key(String),
    Index(usize),
}

impl JsonPath {
    /// Return the keys and zero-based array indices in order from the root.
    pub fn segments(&self) -> &[PathSegment] {
        &self.0
    }

    fn key(&self, key: &str) -> JsonPath {
        let mut segments = self.0.clone();
        segments.push(PathSegment::Key(key.to_owned()));
        JsonPath(segments)
    }

    fn index(&self, index: usize) -> JsonPath {
        let mut segments = self.0.clone();
        segments.push(PathSegment::Index(index));
        JsonPath(segments)
    }
}

impl fmt::Display for JsonPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("$")?;
        for segment in &self.0 {
            match segment {
                PathSegment::Key(key) => write!(f, "[{key:?}]")?,
                PathSegment::Index(index) => write!(f, "[{index}]")?,
            }
        }
        Ok(())
    }
}

/// Where [`parse_dgspec`] stopped and why it couldn't read the document.
#[derive(Debug, Clone)]
pub struct DgSpecDecline {
    pub path: JsonPath,
    pub reason: DgSpecDeclineReason,
}

/// Why Borzoi couldn't determine how NuGet would read the spec.
#[derive(Debug, Clone)]
pub enum DgSpecDeclineReason {
    /// The input isn't valid JSON. This includes comments and trailing
    /// commas, which NuGet permits.
    Syntax(String),
    /// Borzoi doesn't recognise the last key in the path.
    UnmodelledKey,
    /// An object repeats the last key in the path.
    DuplicateKey,
    /// A required key is missing from the object at `path`.
    MissingKey(&'static str),
    /// The JSON value has the wrong type.
    WrongType {
        expected: JsonKind,
        found: JsonKind,
    },
    /// `format` is not the integer 1.
    UnsupportedFormat,
    /// `projectStyle` is not `PackageReference`.
    UnsupportedProjectStyle(String),
    /// The project's key differs from its `projectUniqueName`. NuGet
    /// identifies the project by `projectUniqueName`.
    ProjectKeyMismatch {
        unique_name: String,
    },
    /// Two package IDs at the same level differ only in case or are
    /// identical. The path identifies the second occurrence.
    DuplicatePackageId,
    /// NuGet might treat two names in this object as the same name.
    AmbiguousName,
    /// A key or string contains `$(`. Depending on the environment, NuGet
    /// may expand a macro such as `$(User)`.
    MacroLike,
    /// Borzoi couldn't identify the framework. NuGet accepts some unusual
    /// forms such as `net8.0-1` that Borzoi can't interpret reliably.
    UnsupportedFramework,
    Version(VersionParseError),
    Range(RangeParseError),
    Framework(FrameworkParseError),
    PackageId(PackageIdParseError),
    /// The package ID has leading or trailing whitespace. NuGet retains it
    /// and [`PackageId::parse`] would remove it.
    UntrimmedPackageId,
    /// The list of flags includes a name Borzoi doesn't recognise.
    UnrecognisedFlag(String),
    /// Borzoi doesn't recognise this dependency's `target`.
    UnrecognisedTarget(String),
    /// A warning code not spelled exactly as one of [`NuGetLogCode`]'s names.
    UnrecognisedLogCode(String),
    /// An `imports` entry that is empty or not a specific framework.
    UnsupportedImport,
    /// A framework reference with an empty name, which the reader refuses.
    EmptyFrameworkReferenceName,
}

impl fmt::Display for DgSpecDecline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = &self.path;
        match &self.reason {
            DgSpecDeclineReason::Syntax(message) => write!(f, "not JSON: {message}"),
            DgSpecDeclineReason::UnmodelledKey => {
                write!(f, "{path}: Borzoi doesn't recognise this key")
            }
            DgSpecDeclineReason::DuplicateKey => write!(f, "{path}: key appears more than once"),
            DgSpecDeclineReason::MissingKey(key) => write!(f, "{path}: missing {key:?}"),
            DgSpecDeclineReason::WrongType { expected, found } => {
                write!(f, "{path}: expected {expected}, found {found}")
            }
            DgSpecDeclineReason::UnsupportedFormat => {
                write!(f, "{path}: Borzoi supports only format 1")
            }
            DgSpecDeclineReason::UnsupportedProjectStyle(style) => {
                write!(f, "{path}: project style {style:?} is not PackageReference")
            }
            DgSpecDeclineReason::ProjectKeyMismatch { unique_name } => {
                write!(
                    f,
                    "{path}: key differs from projectUniqueName {unique_name:?}"
                )
            }
            DgSpecDeclineReason::DuplicatePackageId => {
                write!(f, "{path}: duplicate package ID (ignoring case)")
            }
            DgSpecDeclineReason::MacroLike => {
                write!(
                    f,
                    "{path}: contains `$(`, which NuGet may expand as a macro"
                )
            }
            DgSpecDeclineReason::AmbiguousName => {
                write!(
                    f,
                    "{path}: NuGet might merge this name with another in the same object"
                )
            }
            DgSpecDeclineReason::UnsupportedFramework => {
                write!(f, "{path}: framework is unsupported")
            }
            DgSpecDeclineReason::Version(error) => write!(f, "{path}: {error}"),
            DgSpecDeclineReason::Range(error) => write!(f, "{path}: {error}"),
            DgSpecDeclineReason::Framework(error) => write!(f, "{path}: {error}"),
            DgSpecDeclineReason::PackageId(error) => write!(f, "{path}: {error}"),
            DgSpecDeclineReason::UntrimmedPackageId => {
                write!(f, "{path}: package id has surrounding whitespace")
            }
            DgSpecDeclineReason::UnrecognisedFlag(token) => {
                write!(f, "{path}: unrecognised flag {token:?}")
            }
            DgSpecDeclineReason::UnrecognisedTarget(target) => {
                write!(f, "{path}: unrecognised dependency target {target:?}")
            }
            DgSpecDeclineReason::UnrecognisedLogCode(code) => {
                write!(f, "{path}: unrecognised warning code {code:?}")
            }
            DgSpecDeclineReason::UnsupportedImport => {
                write!(f, "{path}: import is empty or not a specific framework")
            }
            DgSpecDeclineReason::EmptyFrameworkReferenceName => {
                write!(f, "{path}: framework reference has an empty name")
            }
        }
    }
}

impl Error for DgSpecDecline {}

type Parsed<T> = Result<T, DgSpecDecline>;

fn decline<T>(path: JsonPath, reason: DgSpecDeclineReason) -> Parsed<T> {
    Err(DgSpecDecline { path, reason })
}

/// Read NuGet's format 1 JSON and apply its defaults. Each project must use
/// `PackageReference` and its key must match its `projectUniqueName`.
///
/// Pass the original JSON text, including any leading byte-order mark.
/// Converting the document to a map first can hide duplicate keys. This
/// parser rejects duplicates and unknown fields even when NuGet ignores
/// them. [`DgSpecDecline`] identifies the problem and its location.
///
/// For example, a project can ask to download two versions of a package
/// in one entry. Both ranges belong to that package.
///
/// ```
/// use borzoi_nuget::dgspec::parse_dgspec;
///
/// let spec = parse_dgspec(r#"{
///     "format": 1,
///     "restore": {"/src/App.fsproj": {}},
///     "projects": {
///         "/src/App.fsproj": {
///             "restore": {
///                 "projectUniqueName": "/src/App.fsproj",
///                 "projectStyle": "PackageReference"
///             },
///             "frameworks": {
///                 "net8.0": {
///                     "downloadDependencies": [
///                         {"name": "Tools", "version": "[1.0.0];[2.0.0]"}
///                     ]
///                 }
///             }
///         }
///     }
/// }"#).unwrap();
///
/// let downloads = &spec.projects[0].frameworks[0].download_dependencies;
/// assert_eq!(downloads.len(), 1);
/// assert_eq!(downloads[0].ranges.len(), 2);
/// ```
pub fn parse_dgspec(text: &str) -> Result<DependencyGraphSpec, DgSpecDecline> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root = match json::parse(text) {
        Ok(root) => root,
        Err(error) => {
            return decline(
                JsonPath::default(),
                DgSpecDeclineReason::Syntax(error.to_string()),
            );
        }
    };
    let path = JsonPath::default();
    reject_possible_macros(&path, &root)?;
    let mut fields = Fields::new(&path, &root)?;

    match fields.take("format") {
        Some((format_path, Json::Number(n))) if n.as_u64() == Some(1) => {
            let _ = format_path;
        }
        Some((format_path, _)) => {
            return decline(format_path, DgSpecDeclineReason::UnsupportedFormat);
        }
        None => return decline(path.clone(), DgSpecDeclineReason::MissingKey("format")),
    }

    let mut restore = Vec::new();
    if let Some((restore_path, value)) = fields.take("restore") {
        for (entry_path, name, entry) in Fields::new(&restore_path, value)?.into_named_members()? {
            Fields::new(&entry_path, entry)?.finish()?;
            restore.push(name.to_owned());
        }
    }

    let mut projects: Vec<PackageSpec> = Vec::new();
    if let Some((projects_path, value)) = fields.take("projects") {
        for (project_path, key, project) in
            Fields::new(&projects_path, value)?.into_named_members()?
        {
            let spec = package_spec(&project_path, project)?;
            if spec.restore.project_unique_name != key {
                return decline(
                    project_path,
                    DgSpecDeclineReason::ProjectKeyMismatch {
                        unique_name: spec.restore.project_unique_name,
                    },
                );
            }
            projects.push(spec);
        }
    }
    fields.finish()?;

    Ok(DependencyGraphSpec { restore, projects })
}

/// Reject keys and strings whose meaning can depend on NuGet's macro settings.
fn reject_possible_macros(path: &JsonPath, value: &Json) -> Parsed<()> {
    // With NUGET_ENABLE_EXPERIMENTAL_MACROS set, NuGet can expand
    // `$(User)` in paths. The JSON alone can't tell us which value to use.
    const MACRO: &str = "$(";
    match value {
        Json::String(s) if s.contains(MACRO) => {
            decline(path.clone(), DgSpecDeclineReason::MacroLike)
        }
        Json::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(index, item)| reject_possible_macros(&path.index(index), item)),
        Json::Object(members) => members.iter().try_for_each(|(key, item)| {
            let member_path = path.key(key);
            if key.contains(MACRO) {
                return decline(member_path, DgSpecDeclineReason::MacroLike);
            }
            reject_possible_macros(&member_path, item)
        }),
        _ => Ok(()),
    }
}

fn package_spec(path: &JsonPath, value: &Json) -> Parsed<PackageSpec> {
    let mut fields = Fields::new(path, value)?;
    let (version, is_default_version) = match fields.take("version") {
        Some((p, v)) => (version(&p, v)?, false),
        None => (
            NuGetVersion::parse("1.0.0").expect("1.0.0 is a version"),
            true,
        ),
    };
    let restore = match fields.take("restore") {
        Some((p, v)) => restore_metadata(&p, v)?,
        None => return decline(path.clone(), DgSpecDeclineReason::MissingKey("restore")),
    };
    let mut frameworks = Vec::new();
    if let Some((frameworks_path, v)) = fields.take("frameworks") {
        for (p, alias, f) in Fields::new(&frameworks_path, v)?.into_named_members()? {
            frameworks.push(target_framework(&p, alias, f)?);
        }
    }
    fields.finish()?;
    Ok(PackageSpec {
        version,
        is_default_version,
        restore,
        frameworks,
    })
}

fn restore_metadata(path: &JsonPath, value: &Json) -> Parsed<ProjectRestoreMetadata> {
    let mut fields = Fields::new(path, value)?;
    let project_unique_name = match fields.take("projectUniqueName") {
        Some((p, v)) => string(&p, v)?,
        None => {
            return decline(
                path.clone(),
                DgSpecDeclineReason::MissingKey("projectUniqueName"),
            );
        }
    };
    match fields.take("projectStyle") {
        Some((p, v)) => {
            let style = string(&p, v)?;
            if style != "PackageReference" {
                return decline(p, DgSpecDeclineReason::UnsupportedProjectStyle(style));
            }
        }
        None => {
            return decline(
                path.clone(),
                DgSpecDeclineReason::MissingKey("projectStyle"),
            );
        }
    }
    let project_name = fields.optional("projectName", string)?;
    let project_path = fields.optional("projectPath", string)?;
    let output_path = fields.optional("outputPath", string)?;
    let packages_path = fields.optional("packagesPath", string)?;

    let mut sources = Vec::new();
    if let Some((sources_path, v)) = fields.take("sources") {
        for (p, source, options) in Fields::new(&sources_path, v)?.into_named_members()? {
            Fields::new(&p, options)?.finish()?;
            sources.push(source.to_owned());
        }
    }
    let fallback_folders = fields
        .optional("fallbackFolders", strings)?
        .unwrap_or_default();
    let config_file_paths = fields
        .optional("configFilePaths", strings)?
        .unwrap_or_default();
    let original_target_frameworks = fields
        .optional("originalTargetFrameworks", strings)?
        .unwrap_or_default();

    let mut frameworks = Vec::new();
    if let Some((frameworks_path, v)) = fields.take("frameworks") {
        for (p, alias, f) in Fields::new(&frameworks_path, v)?.into_named_members()? {
            frameworks.push(restore_framework(&p, alias, f)?);
        }
    }

    let cross_targeting = fields.flag("crossTargeting")?;
    let skip_content_file_write = fields.flag("skipContentFileWrite")?;
    let central_package_versions_enabled =
        fields.flag("centralPackageVersionsManagementEnabled")?;
    let central_package_transitive_pinning_enabled =
        fields.flag("CentralPackageTransitivePinningEnabled")?;
    let using_microsoft_net_sdk = fields
        .optional("UsingMicrosoftNETSdk", boolean)?
        .unwrap_or(true);
    let sdk_analysis_level = fields.optional("SdkAnalysisLevel", version)?;
    let warning_properties = fields
        .optional("warningProperties", warning_properties)?
        .unwrap_or_default();
    let restore_lock_properties = fields
        .optional("restoreLockProperties", restore_lock_properties)?
        .unwrap_or_default();
    let restore_audit_properties =
        fields.optional("restoreAuditProperties", restore_audit_properties)?;
    fields.finish()?;

    Ok(ProjectRestoreMetadata {
        project_unique_name,
        project_name,
        project_path,
        output_path,
        packages_path,
        sources,
        fallback_folders,
        config_file_paths,
        frameworks,
        original_target_frameworks,
        cross_targeting,
        skip_content_file_write,
        warning_properties,
        restore_lock_properties,
        central_package_versions_enabled,
        central_package_transitive_pinning_enabled,
        restore_audit_properties,
        sdk_analysis_level,
        using_microsoft_net_sdk,
    })
}

fn restore_framework(path: &JsonPath, alias: &str, value: &Json) -> Parsed<RestoreFrameworkInfo> {
    let mut fields = Fields::new(path, value)?;
    let target_alias = fields.optional("targetAlias", string)?.unwrap_or_default();
    let framework = effective_framework(path, alias, &mut fields)?;
    let mut project_references = Vec::new();
    if let Some((references_path, v)) = fields.take("projectReferences") {
        for (p, unique_name, reference) in Fields::new(&references_path, v)?.into_named_members()? {
            let mut reference_fields = Fields::new(&p, reference)?;
            let project_path = reference_fields.optional("projectPath", string)?;
            let include_assets = reference_fields
                .optional("includeAssets", reference_flags)?
                .flatten()
                .unwrap_or(LibraryIncludeFlags::ALL);
            let exclude_assets = reference_fields
                .optional("excludeAssets", reference_flags)?
                .flatten()
                .unwrap_or(LibraryIncludeFlags::NONE);
            let private_assets = reference_fields
                .optional("privateAssets", reference_flags)?
                .flatten()
                .unwrap_or(LibraryIncludeFlags::DEFAULT_SUPPRESS_PARENT);
            reference_fields.finish()?;
            project_references.push(ProjectRestoreReference {
                project_unique_name: unique_name.to_owned(),
                project_path,
                include_assets,
                exclude_assets,
                private_assets,
            });
        }
    }
    fields.finish()?;
    Ok(RestoreFrameworkInfo {
        target_alias,
        framework,
        project_references,
    })
}

fn warning_properties(path: &JsonPath, value: &Json) -> Parsed<WarningProperties> {
    let mut fields = Fields::new(path, value)?;
    let all_warnings_as_errors = fields.flag("allWarningsAsErrors")?;
    let mut set = |key: &'static str| -> Parsed<BTreeSet<NuGetLogCode>> {
        Ok(fields
            .optional(key, log_codes)?
            .unwrap_or_default()
            .into_iter()
            .collect())
    };
    let warnings_as_errors = set("warnAsError")?;
    let no_warn = set("noWarn")?;
    let warnings_not_as_errors = set("warnNotAsError")?;
    fields.finish()?;
    Ok(WarningProperties {
        all_warnings_as_errors,
        warnings_as_errors,
        no_warn,
        warnings_not_as_errors,
    })
}

fn restore_lock_properties(path: &JsonPath, value: &Json) -> Parsed<RestoreLockProperties> {
    let mut fields = Fields::new(path, value)?;
    let restore_packages_with_lock_file = fields.optional("restorePackagesWithLockFile", string)?;
    let nuget_lock_file_path = fields.optional("nuGetLockFilePath", string)?;
    let restore_locked_mode = fields.flag("restoreLockedMode")?;
    fields.finish()?;
    Ok(RestoreLockProperties {
        restore_packages_with_lock_file,
        nuget_lock_file_path,
        restore_locked_mode,
    })
}

fn restore_audit_properties(path: &JsonPath, value: &Json) -> Parsed<RestoreAuditProperties> {
    let mut fields = Fields::new(path, value)?;
    let enable_audit = fields.optional("enableAudit", string)?;
    let audit_level = fields.optional("auditLevel", string)?;
    let audit_mode = fields.optional("auditMode", string)?;
    let suppressed_advisories = match fields.take("suppressedAdvisories") {
        Some((p, v)) => {
            let mut advisories = Vec::new();
            for (advisory_path, url, options) in Fields::new(&p, v)?.into_named_members()? {
                // The SDK writes `null`; the reader takes an empty object too.
                if *options != Json::Null {
                    Fields::new(&advisory_path, options)?.finish()?;
                }
                advisories.push(url.to_owned());
            }
            (!advisories.is_empty()).then_some(advisories)
        }
        None => None,
    };
    fields.finish()?;
    Ok(RestoreAuditProperties {
        enable_audit,
        audit_level,
        audit_mode,
        suppressed_advisories,
    })
}

fn target_framework(
    path: &JsonPath,
    alias: &str,
    value: &Json,
) -> Parsed<TargetFrameworkInformation> {
    let mut fields = Fields::new(path, value)?;
    let target_alias = fields.optional("targetAlias", string)?.unwrap_or_default();
    let framework = effective_framework(path, alias, &mut fields)?;

    let mut dependencies = Vec::new();
    if let Some((dependencies_path, v)) = fields.take("dependencies") {
        let mut seen = Ids::default();
        for (p, name, dependency) in Fields::new(&dependencies_path, v)?.into_members() {
            let id = package_id(&p, name)?;
            seen.insert(&p, &id)?;
            dependencies.push(library_dependency(&p, id, dependency)?);
        }
    }
    let imports = fields
        .optional("imports", |p, v| array(p, v, import))?
        .unwrap_or_default();
    let asset_target_fallback = fields.flag("assetTargetFallback")?;
    let warn = fields.flag("warn")?;

    let mut download_dependencies = Vec::new();
    if let Some((downloads_path, v)) = fields.take("downloadDependencies") {
        let mut seen = Ids::default();
        for (index, item) in as_array(&downloads_path, v)?.iter().enumerate() {
            let p = downloads_path.index(index);
            let mut item_fields = Fields::new(&p, item)?;
            let id = match item_fields.take("name") {
                Some((name_path, name)) => package_id(&name_path, &string(&name_path, name)?)?,
                None => return decline(p, DgSpecDeclineReason::MissingKey("name")),
            };
            seen.insert(&p, &id)?;
            let ranges = match item_fields.take("version") {
                Some((ranges_path, ranges)) => download_ranges(&ranges_path, ranges)?,
                None => return decline(p, DgSpecDeclineReason::MissingKey("version")),
            };
            item_fields.finish()?;
            // Keep one copy of the package ID. Copying a long ID for each
            // range could use memory quadratic in the input size.
            download_dependencies.push(DownloadDependency { id, ranges });
        }
    }

    let central_package_versions = fields
        .optional("centralPackageVersions", package_ranges)?
        .unwrap_or_default();
    let packages_to_prune = fields
        .optional("packagesToPrune", package_ranges)?
        .unwrap_or_default();

    let mut framework_references = Vec::new();
    if let Some((references_path, v)) = fields.take("frameworkReferences") {
        for (p, name, reference) in Fields::new(&references_path, v)?.into_named_members()? {
            if name.is_empty() {
                return decline(p, DgSpecDeclineReason::EmptyFrameworkReferenceName);
            }
            let mut reference_fields = Fields::new(&p, reference)?;
            let private_assets = reference_fields
                .optional("privateAssets", framework_dependency_flags)?
                .unwrap_or(FrameworkDependencyFlags::NONE);
            reference_fields.finish()?;
            framework_references.push(FrameworkReference {
                name: name.to_owned(),
                private_assets,
            });
        }
    }
    let runtime_identifier_graph_path = fields.optional("runtimeIdentifierGraphPath", string)?;
    fields.finish()?;

    Ok(TargetFrameworkInformation {
        target_alias,
        framework,
        dependencies,
        imports,
        asset_target_fallback,
        warn,
        download_dependencies,
        central_package_versions,
        framework_references,
        packages_to_prune,
        runtime_identifier_graph_path,
    })
}

fn library_dependency(path: &JsonPath, id: PackageId, value: &Json) -> Parsed<LibraryDependency> {
    let mut fields = Fields::new(path, value)?;
    let range = match fields.take("version") {
        Some((p, v)) => range_value(&p, v)?,
        // The reader refuses a package dependency without a range.
        None => return decline(path.clone(), DgSpecDeclineReason::MissingKey("version")),
    };
    let target = fields
        .optional("target", dependency_target)?
        .unwrap_or(LibraryDependencyTarget::UNSPECIFIED);
    let include = fields
        .optional("include", include_flags)?
        .unwrap_or(LibraryIncludeFlags::ALL);
    let exclude = fields
        .optional("exclude", include_flags)?
        .unwrap_or(LibraryIncludeFlags::NONE);
    let suppress_parent = fields
        .optional("suppressParent", include_flags)?
        .unwrap_or(LibraryIncludeFlags::DEFAULT_SUPPRESS_PARENT);
    let no_warn = fields.optional("noWarn", log_codes)?.unwrap_or_default();
    let auto_referenced = fields.flag("autoReferenced")?;
    let version_centrally_managed = fields.flag("versionCentrallyManaged")?;
    let generate_path_property = fields.flag("generatePathProperty")?;
    let aliases = fields.optional("aliases", string)?;
    let version_override = fields.optional("versionOverride", range_value)?;
    fields.finish()?;
    Ok(LibraryDependency {
        id,
        range,
        target,
        include: include.without(exclude),
        suppress_parent,
        no_warn,
        auto_referenced,
        version_centrally_managed,
        generate_path_property,
        aliases,
        version_override,
    })
}

/// The `framework` field when present, else the alias key it sits under.
fn effective_framework(
    path: &JsonPath,
    alias: &str,
    fields: &mut Fields,
) -> Parsed<NuGetFramework> {
    match fields.take("framework") {
        Some((p, v)) => framework_value(&p, v),
        None => framework_text(path, alias),
    }
}

/// Read a specific framework to use as a fallback. Borzoi rejects both
/// empty entries and non-specific frameworks such as `any`.
fn import(path: &JsonPath, value: &Json) -> Parsed<NuGetFramework> {
    let framework = framework_value(path, value)?;
    if !framework.is_specific_framework() {
        return decline(path.clone(), DgSpecDeclineReason::UnsupportedImport);
    }
    Ok(framework)
}

fn package_ranges(path: &JsonPath, value: &Json) -> Parsed<Vec<PackageRangeEntry>> {
    let mut entries = Vec::new();
    let mut seen = Ids::default();
    for (p, name, range) in Fields::new(path, value)?.into_members() {
        let id = package_id(&p, name)?;
        seen.insert(&p, &id)?;
        entries.push(PackageRangeEntry {
            id,
            range: range_value(&p, range)?,
        });
    }
    Ok(entries)
}

/// Package ids seen so far at one level, to decline a case-insensitive repeat.
#[derive(Default)]
struct Ids(BTreeSet<PackageId>);

impl Ids {
    fn insert(&mut self, path: &JsonPath, id: &PackageId) -> Parsed<()> {
        if self.0.insert(id.clone()) {
            Ok(())
        } else {
            decline(path.clone(), DgSpecDeclineReason::DuplicatePackageId)
        }
    }
}

fn package_id(path: &JsonPath, text: &str) -> Parsed<PackageId> {
    let id = PackageId::parse(text)
        .or_else(|error| decline(path.clone(), DgSpecDeclineReason::PackageId(error)))?;
    if id.as_str() != text {
        return decline(path.clone(), DgSpecDeclineReason::UntrimmedPackageId);
    }
    Ok(id)
}

/// A comma-separated list of [`LibraryIncludeFlags`] names, ignoring ASCII case
/// and the spaces around each name. The empty string is no flags. Only spaces
/// are trimmed: the reader does not recognise a name next to a tab.
fn include_flags(path: &JsonPath, value: &Json) -> Parsed<LibraryIncludeFlags> {
    let text = string(path, value)?;
    let mut flags = LibraryIncludeFlags::NONE;
    if text.is_empty() {
        return Ok(flags);
    }
    for token in text.split(',') {
        let token = token.trim_matches(' ');
        match LibraryIncludeFlags::named(token) {
            Some(named) => flags = flags.union(named),
            None => {
                return decline(
                    path.clone(),
                    DgSpecDeclineReason::UnrecognisedFlag(token.to_owned()),
                );
            }
        }
    }
    Ok(flags)
}

/// A project reference's flags: [`include_flags`], except that the empty
/// string means the field's default rather than no flags.
fn reference_flags(path: &JsonPath, value: &Json) -> Parsed<Option<LibraryIncludeFlags>> {
    if *value == Json::String(String::new()) {
        return Ok(None);
    }
    include_flags(path, value).map(Some)
}

fn dependency_target(path: &JsonPath, value: &Json) -> Parsed<LibraryDependencyTarget> {
    let text = string(path, value)?;
    if text.eq_ignore_ascii_case("Package") {
        Ok(LibraryDependencyTarget::PACKAGE)
    } else if text.eq_ignore_ascii_case("Project") {
        Ok(LibraryDependencyTarget::PROJECT)
    } else {
        decline(path.clone(), DgSpecDeclineReason::UnrecognisedTarget(text))
    }
}

fn framework_dependency_flags(path: &JsonPath, value: &Json) -> Parsed<FrameworkDependencyFlags> {
    let text = string(path, value)?;
    if text.eq_ignore_ascii_case("all") {
        Ok(FrameworkDependencyFlags::ALL)
    } else if text.eq_ignore_ascii_case("none") {
        Ok(FrameworkDependencyFlags::NONE)
    } else {
        decline(path.clone(), DgSpecDeclineReason::UnrecognisedFlag(text))
    }
}

fn log_codes(path: &JsonPath, value: &Json) -> Parsed<Vec<NuGetLogCode>> {
    array(path, value, |p, v| {
        let text = string(p, v)?;
        NuGetLogCode::parse(&text)
            .ok_or(())
            .or_else(|()| decline(p.clone(), DgSpecDeclineReason::UnrecognisedLogCode(text)))
    })
}

fn version(path: &JsonPath, value: &Json) -> Parsed<NuGetVersion> {
    let text = string(path, value)?;
    NuGetVersion::parse(&text)
        .or_else(|error| decline(path.clone(), DgSpecDeclineReason::Version(error)))
}

/// Read the ranges in a `PackageDownload` entry. A blank `version` string
/// is an error. A string containing only `;` requests no downloads.
fn download_ranges(path: &JsonPath, value: &Json) -> Parsed<Vec<VersionRange>> {
    let text = string(path, value)?;
    if text.is_empty() {
        return decline(
            path.clone(),
            DgSpecDeclineReason::Range(RangeParseError::Empty),
        );
    }
    text.split(';')
        .filter(|piece| !piece.is_empty())
        .map(|piece| {
            VersionRange::parse(piece)
                .or_else(|error| decline(path.clone(), DgSpecDeclineReason::Range(error)))
        })
        .collect()
}

fn range_value(path: &JsonPath, value: &Json) -> Parsed<VersionRange> {
    let text = string(path, value)?;
    VersionRange::parse(&text)
        .or_else(|error| decline(path.clone(), DgSpecDeclineReason::Range(error)))
}

fn framework_value(path: &JsonPath, value: &Json) -> Parsed<NuGetFramework> {
    framework_text(path, &string(path, value)?)
}

fn framework_text(path: &JsonPath, text: &str) -> Parsed<NuGetFramework> {
    let framework = NuGetFramework::parse(text)
        .or_else(|error| decline(path.clone(), DgSpecDeclineReason::Framework(error)))?;
    if framework.is_unsupported() {
        return decline(path.clone(), DgSpecDeclineReason::UnsupportedFramework);
    }
    Ok(framework)
}

fn string(path: &JsonPath, value: &Json) -> Parsed<String> {
    match value {
        Json::String(s) => Ok(s.clone()),
        other => wrong_type(path, JsonKind::String, other),
    }
}

fn boolean(path: &JsonPath, value: &Json) -> Parsed<bool> {
    match value {
        Json::Bool(b) => Ok(*b),
        other => wrong_type(path, JsonKind::Bool, other),
    }
}

fn strings(path: &JsonPath, value: &Json) -> Parsed<Vec<String>> {
    array(path, value, string)
}

fn as_array<'a>(path: &JsonPath, value: &'a Json) -> Parsed<&'a [Json]> {
    match value {
        Json::Array(items) => Ok(items),
        other => wrong_type(path, JsonKind::Array, other),
    }
}

fn array<T>(
    path: &JsonPath,
    value: &Json,
    item: impl Fn(&JsonPath, &Json) -> Parsed<T>,
) -> Parsed<Vec<T>> {
    as_array(path, value)?
        .iter()
        .enumerate()
        .map(|(index, v)| item(&path.index(index), v))
        .collect()
}

fn wrong_type<T>(path: &JsonPath, expected: JsonKind, found: &Json) -> Parsed<T> {
    decline(
        path.clone(),
        DgSpecDeclineReason::WrongType {
            expected,
            found: found.kind(),
        },
    )
}

/// Read one JSON object. [`Self::finish`] checks that every key was handled.
struct Fields<'a> {
    path: JsonPath,
    members: &'a [(String, Json)],
    taken: Vec<bool>,
}

impl<'a> Fields<'a> {
    /// Check that the value is an object with no repeated keys.
    fn new(path: &JsonPath, value: &'a Json) -> Parsed<Fields<'a>> {
        let Json::Object(members) = value else {
            return wrong_type(path, JsonKind::Object, value);
        };
        let mut keys = BTreeSet::new();
        for (key, _) in members {
            if !keys.insert(key.as_str()) {
                return decline(path.key(key), DgSpecDeclineReason::DuplicateKey);
            }
        }
        Ok(Fields {
            path: path.clone(),
            members,
            taken: vec![false; members.len()],
        })
    }

    fn take(&mut self, key: &str) -> Option<(JsonPath, &'a Json)> {
        let index = self.members.iter().position(|(k, _)| k == key)?;
        self.taken[index] = true;
        Some((self.path.key(key), &self.members[index].1))
    }

    fn optional<T>(
        &mut self,
        key: &str,
        read: impl FnOnce(&JsonPath, &'a Json) -> Parsed<T>,
    ) -> Parsed<Option<T>> {
        self.take(key).map(|(p, v)| read(&p, v)).transpose()
    }

    /// A boolean that is `false` when absent.
    fn flag(&mut self, key: &str) -> Parsed<bool> {
        Ok(self.optional(key, boolean)?.unwrap_or(false))
    }

    /// Read entries keyed by name. Reject keys NuGet might merge or overwrite.
    fn into_named_members(self) -> Parsed<impl Iterator<Item = (JsonPath, &'a str, &'a Json)>> {
        // NuGet compares some names ignoring case, including project paths
        // on case-insensitive file systems. Rust's case conversions may differ
        // from .NET's outside ASCII, so we can't rule out a collision there.
        let has_cased_non_ascii = |key: &str| {
            key.chars().any(|c| {
                !c.is_ascii()
                    && (c.to_lowercase().ne(std::iter::once(c))
                        || c.to_uppercase().ne(std::iter::once(c)))
            })
        };
        let mut folded = BTreeSet::new();
        for (key, _) in self.members {
            if (self.members.len() > 1 && has_cased_non_ascii(key))
                || !folded.insert(key.to_ascii_lowercase())
            {
                return decline(self.path.key(key), DgSpecDeclineReason::AmbiguousName);
            }
        }
        Ok(self.into_members())
    }

    /// Every member as `(path, key, value)`, for objects keyed by name rather
    /// than by a fixed vocabulary.
    fn into_members(self) -> impl Iterator<Item = (JsonPath, &'a str, &'a Json)> {
        let path = self.path;
        self.members
            .iter()
            .map(move |(key, value)| (path.key(key), key.as_str(), value))
    }

    fn finish(self) -> Parsed<()> {
        match self.taken.iter().position(|taken| !taken) {
            Some(index) => decline(
                self.path.key(&self.members[index].0),
                DgSpecDeclineReason::UnmodelledKey,
            ),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod download_tests {
    use super::*;

    /// The document `minimal()` in `tests/all/dgspec_diff.rs` builds, its
    /// net8.0 framework given one download whose `version` is `version`.
    fn with_download(version: &str) -> String {
        let version = serde_json::to_string(version).unwrap();
        format!(
            r#"{{
                "format": 1,
                "restore": {{"/r/P.fsproj": {{}}}},
                "projects": {{"/r/P.fsproj": {{
                    "version": "1.0.0",
                    "restore": {{
                        "projectUniqueName": "/r/P.fsproj",
                        "projectName": "P",
                        "projectPath": "/r/P.fsproj",
                        "outputPath": "/r/obj/",
                        "projectStyle": "PackageReference"
                    }},
                    "frameworks": {{"net8.0": {{
                        "targetAlias": "net8.0",
                        "dependencies": {{"A": {{"target": "Package", "version": "[1.0.0, )"}}}},
                        "downloadDependencies": [{{"name": "X", "version": {version}}}]
                    }}}}
                }}}}
            }}"#
        )
    }

    /// The downloads NuGet reads, as `(id, normalised range)`, or `None`
    /// where the reader declines.
    fn downloads(version: &str) -> Option<Vec<(String, String)>> {
        let spec = parse_dgspec(&with_download(version)).ok()?;
        Some(
            spec.projects[0].frameworks[0]
                .download_dependencies
                .iter()
                .flat_map(|download| {
                    download.ranges.iter().map(|range| {
                        (
                            download.id.as_str().to_owned(),
                            range.to_normalized_string(),
                        )
                    })
                })
                .collect(),
        )
    }

    fn exact(id: &str, version: &str) -> (String, String) {
        (id.to_owned(), format!("[{version}, {version}]"))
    }

    /// NuGet splits a download's `version` on `;` and reads one download per
    /// non-empty piece: what the SDK writes for a `PackageDownload` of two
    /// versions, and what `write_restore_graph` writes.
    #[test]
    fn a_download_of_several_versions_is_one_download_each() {
        assert_eq!(
            downloads("[8.0.31, 8.0.31];[9.0.0, 9.0.0]"),
            Some(vec![exact("X", "8.0.31"), exact("X", "9.0.0")])
        );
        assert_eq!(downloads(";[1.0.0];"), Some(vec![exact("X", "1.0.0")]));
        assert_eq!(downloads(";"), Some(vec![]));
    }

    /// NuGet throws on an empty `version` before it splits, and on a piece
    /// that is no range, whitespace included.
    #[test]
    fn an_empty_version_or_a_piece_that_is_no_range_declines() {
        for version in ["", "[1.0.0]; ", " ", "[1.0.0];x"] {
            assert_eq!(downloads(version), None, "{version:?}");
        }
    }
}
