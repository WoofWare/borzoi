//! Select packages for one project from the dependency graph that MSBuild
//! produced. See [`resolve_dgspec`] for the inputs and guarantees.
//!
//! Three things can prevent an answer even when every selected package is
//! already installed.
//!
//! - A different version of NuGet can make a different choice from the same
//!   JSON. We only resolve graphs for [verified builds](verified_nuget_identities).
//! - NuGet can reject a package it examined before choosing another version.
//!   [`check_metadata`] checks the `.nuspec` file and `.nupkg.metadata` marker
//!   of every version NuGet might read.
//! - After choosing the packages, NuGet still checks their compatibility with
//!   the project's target frameworks. For example, NuGet can reject a package
//!   with `lib/` files that the project can't use. [`check_compatibility`]
//!   therefore looks at the files in each selected package.

use super::environment::{EnvironmentDecline, check_environment};
use super::nuspec::{NuspecDecline, nuspec_is_admitted};
use super::{
    DependencyGraphSpec, DownloadDependency, FrameworkReference, LibraryDependency,
    LibraryDependencyTarget, LibraryIncludeFlags, NuGetLogCode, PackageRangeEntry, PackageSpec,
    ProjectRestoreMetadata, ProjectRestoreReference, RestoreAuditProperties, RestoreFrameworkInfo,
    RestoreLockProperties, TargetFrameworkInformation, WarningProperties,
};
use crate::assets::content_model_framework;
use crate::{
    AssetSelectionDecline, EdgeTarget, NuGetFramework, NuGetVersion, PackageId, PackageIdentity,
    PackagePaths, PackageReadError, ProjectEdge, ProjectGraph, ProjectNode, ResolveDecline,
    ResolvedPackageClosure, TargetContext, VersionRange, list_package_files,
    read_installed_package, resolve_graph, select_compile_assets,
};

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::path::Path;

/// One NuGet build per line. The integration tests compare this list with
/// the builds they checked against NuGet itself.
const VERIFIED: &str = include_str!("verified_nuget.txt");

/// The build of NuGet that would perform the restore.
///
/// Use the full `AssemblyInformationalVersion` of the `NuGet.Commands.dll`
/// that the restore task loads. This identifies the source commit. Two builds
/// can have the same release number and resolve packages differently.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NuGetIdentity(String);

impl NuGetIdentity {
    /// Record the informational version, including any build suffix. Use
    /// [`Self::is_verified`] to check whether Borzoi supports this build.
    pub fn new(informational_version: impl Into<String>) -> NuGetIdentity {
        NuGetIdentity(informational_version.into())
    }

    /// Return the original informational version.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Has Borzoi checked its restore behaviour against this NuGet build?
    pub fn is_verified(&self) -> bool {
        verified_nuget_identities().any(|verified| verified == self.0)
    }
}

impl fmt::Display for NuGetIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// List the NuGet builds supported by [`resolve_dgspec`] and
/// [`write_restore_graph`](super::write_restore_graph).
pub fn verified_nuget_identities() -> impl Iterator<Item = &'static str> {
    VERIFIED
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// A restore setting that [`resolve_dgspec`] can't handle for this project.
/// Several settings can prevent resolution at the same time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UnmodelledField {
    /// A project name is missing, empty, or duplicates another name ignoring
    /// case. When the graph includes project references, every project name
    /// must also be a valid package ID.
    ProjectName,
    /// The spec must give a nonempty `restore.packagesPath` without
    /// control characters.
    PackagesPath,
    /// Every package source must be an absolute path to a local folder.
    /// See [`DgSpecResolveDecline::SourceHoldsPackage`] for checks on its contents.
    Sources,
    /// NuGet could find packages in a fallback folder outside the global
    /// packages folder.
    FallbackFolders,
    /// NuGet might use a lock file to choose package versions. Borzoi
    /// requires an explicit absolute lock file path with no file at that
    /// path. The project must also leave locked mode off and mustn't
    /// request a lock file.
    LockFile,
    /// The spec must explicitly disable auditing. Otherwise NuGet can
    /// consult package sources and issue warnings.
    Audit,
    /// The project sets `UsingMicrosoftNETSdk` to `false`.
    NotMicrosoftNetSdk,
    /// When central package management is enabled, each dependency must be
    /// centrally managed and explicit. Central versions and overrides must
    /// be non-floating. With central management off, the project can't use
    /// central versions, overrides or centrally managed dependencies.
    CentralPackageManagement,
    /// An entry in `packagesToPrune` has a floating range or no upper bound.
    PackagesToPrune,
    /// The project lists fallback frameworks in `imports` without enabling
    /// `AssetTargetFallback`.
    PackageTargetFallback,
    /// A dependency doesn't specify `"target": "Package"`. A project might
    /// satisfy it instead.
    DependencyTarget,
    /// The project has no target framework.
    NoFrameworks,
    /// Required metadata is missing or inconsistent. For example, the unique
    /// name must match the absolute project path. The framework aliases in
    /// `originalTargetFrameworks`, `frameworks` and `restore.frameworks` must
    /// agree, and each alias must identify a distinct, specific framework.
    RequiredMetadata,
    /// NuGet reads a configuration file that Borzoi couldn't load or that
    /// uses settings beyond simple source lists.
    Config,
    /// The spec asks NuGet to restore several projects, or includes a project
    /// that can't be reached by following references from the requested one.
    OtherProjects,
}

impl UnmodelledField {
    /// The label used in reports to count this reason for skipping a restore.
    pub fn name(self) -> &'static str {
        match self {
            UnmodelledField::ProjectName => "project-name",
            UnmodelledField::PackagesPath => "packages-path",
            UnmodelledField::Sources => "sources",
            UnmodelledField::FallbackFolders => "fallback-folders",
            UnmodelledField::LockFile => "lock-file",
            UnmodelledField::Audit => "audit",
            UnmodelledField::NotMicrosoftNetSdk => "not-microsoft-net-sdk",
            UnmodelledField::CentralPackageManagement => "central-package-management",
            UnmodelledField::PackagesToPrune => "packages-to-prune",
            UnmodelledField::PackageTargetFallback => "package-target-fallback",
            UnmodelledField::DependencyTarget => "dependency-target",
            UnmodelledField::NoFrameworks => "no-frameworks",
            UnmodelledField::RequiredMetadata => "required-metadata",
            UnmodelledField::Config => "config",
            UnmodelledField::OtherProjects => "other-projects",
        }
    }
}

/// Why Borzoi couldn't predict a successful restore. Some cases identify
/// a known NuGet failure. Others mean NuGet might succeed but Borzoi
/// can't tell which packages it would use.
#[derive(Debug)]
pub enum DgSpecResolveDecline {
    /// Borzoi hasn't verified its results against this NuGet build.
    UnverifiedNuGet { identity: NuGetIdentity },
    /// The project must appear in both `restore` and `projects` under
    /// the same unique name.
    ProjectNotRestored { project: String },
    /// One or more settings prevent resolution. The set is never empty.
    Unmodelled { fields: BTreeSet<UnmodelledField> },
    /// Package resolution failed for the named target framework.
    Resolve {
        target_alias: String,
        decline: Box<ResolveDecline>,
    },
    /// A project reference points to a project missing from the spec.
    /// NuGet reports `NU1105`.
    ProjectReferenceMissing {
        target_alias: String,
        project: String,
    },
    /// The referenced project has no compatible target framework. NuGet
    /// may be able to use a fallback framework. If that fails too, NuGet
    /// reports `NU1201`.
    ProjectIncompatible {
        target_alias: String,
        project: String,
    },
    /// The project treats the warning named by `code` as an error.
    /// If `code` is `None`, the project treats some warnings as errors
    /// and Borzoi couldn't predict exactly which warnings NuGet would issue.
    PromotedWarning {
        target_alias: String,
        code: Option<NuGetLogCode>,
    },
    /// Borzoi couldn't confirm that the package's files are compatible
    /// with this target framework. NuGet may report `NU1202`. If selecting
    /// compile assets failed, `decline` gives the reason.
    CompatibilityUnproven {
        target_alias: String,
        package: Box<PackageIdentity>,
        decline: Option<Box<AssetSelectionDecline>>,
    },
    /// A download must request one exact version and that version must
    /// be installed. NuGet reports `NU1101` for a missing package.
    DownloadUnavailable {
        target_alias: String,
        id: PackageId,
        range: Box<VersionRange>,
    },
    /// Borzoi couldn't verify the metadata for a package NuGet might read.
    /// This can include a version that NuGet ultimately rejects in favour
    /// of another.
    PackageMetadata {
        target_alias: String,
        package: Box<PackageIdentity>,
        decline: PackageMetadataDecline,
    },
    /// Borzoi couldn't read a package while checking the restore.
    PackageRead {
        target_alias: String,
        package: Box<PackageIdentity>,
        source: Box<PackageReadError>,
    },
    /// NuGet might consult a local source and find a different version.
    /// `entry` names a file or directory that could supply the package.
    /// `None` means Borzoi couldn't list the source. An unreadable source
    /// can make NuGet fail with `NU1301`.
    SourceHoldsPackage {
        target_alias: String,
        source: String,
        entry: Option<String>,
    },
    /// Borzoi can't reproduce the effect of the restore environment.
    Environment { decline: EnvironmentDecline },
}

impl fmt::Display for DgSpecResolveDecline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DgSpecResolveDecline::UnverifiedNuGet { identity } => {
                write!(f, "NuGet {identity} is not on the verified list")
            }
            DgSpecResolveDecline::ProjectNotRestored { project } => {
                write!(f, "the spec does not restore {project:?}")
            }
            DgSpecResolveDecline::Unmodelled { fields } => {
                let names: Vec<&str> = fields.iter().map(|field| field.name()).collect();
                write!(f, "unsupported restore settings: {}", names.join(", "))
            }
            DgSpecResolveDecline::Resolve {
                target_alias,
                decline,
            } => write!(f, "framework {target_alias:?}: {decline}"),
            DgSpecResolveDecline::ProjectReferenceMissing {
                target_alias,
                project,
            } => write!(
                f,
                "framework {target_alias:?}: the referenced project {project:?} is missing from the \
                 spec (NU1105)"
            ),
            DgSpecResolveDecline::ProjectIncompatible {
                target_alias,
                project,
            } => write!(
                f,
                "framework {target_alias:?}: the referenced project {project:?} has no \
                 compatible target framework"
            ),
            DgSpecResolveDecline::PromotedWarning { target_alias, code } => match code {
                Some(code) => write!(
                    f,
                    "framework {target_alias:?}: the project treats NuGet warning {code} as an error"
                ),
                None => write!(
                    f,
                    "framework {target_alias:?}: Borzoi can't tell whether NuGet would issue a \
                     warning that the project treats as an error"
                ),
            },
            DgSpecResolveDecline::CompatibilityUnproven {
                target_alias,
                package,
                decline,
            } => {
                write!(
                    f,
                    "framework {target_alias:?}: Borzoi couldn't verify that package {} {} \
                     is compatible with this framework",
                    package.id, package.version
                )?;
                match decline {
                    Some(decline) => write!(f, " ({decline})"),
                    None => Ok(()),
                }
            }
            DgSpecResolveDecline::PackageMetadata {
                target_alias,
                package,
                decline,
            } => write!(
                f,
                "framework {target_alias:?}: package {} {}: {decline}",
                package.id, package.version
            ),
            DgSpecResolveDecline::DownloadUnavailable {
                target_alias,
                id,
                range,
            } => write!(
                f,
                "framework {target_alias:?}: download {id} {range} must specify one exact \
                 version installed in the packages folder"
            ),
            DgSpecResolveDecline::PackageRead {
                target_alias,
                package,
                source,
            } => write!(
                f,
                "framework {target_alias:?}: package {} {} could not be read: {source}",
                package.id, package.version
            ),
            DgSpecResolveDecline::SourceHoldsPackage {
                target_alias,
                source,
                entry: Some(entry),
            } => write!(
                f,
                "framework {target_alias:?}: NuGet may select a package from {source} \
                 because it contains an entry named {entry}"
            ),
            DgSpecResolveDecline::SourceHoldsPackage {
                target_alias,
                source,
                entry: None,
            } => write!(
                f,
                "framework {target_alias:?}: NuGet may need to search {source}, but Borzoi \
                 couldn't list that directory (NU1301)"
            ),
            DgSpecResolveDecline::Environment { decline } => write!(f, "{decline}"),
        }
    }
}

impl Error for DgSpecResolveDecline {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            DgSpecResolveDecline::Resolve { decline, .. } => Some(decline.as_ref()),
            DgSpecResolveDecline::CompatibilityUnproven {
                decline: Some(decline),
                ..
            } => Some(decline.as_ref()),
            DgSpecResolveDecline::PackageRead { source, .. } => Some(source.as_ref()),
            _ => None,
        }
    }
}

/// Which part of an installed package prevented Borzoi from resolving it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageMetadataDecline {
    /// Borzoi couldn't verify the package's `.nuspec` file.
    Nuspec(NuspecDecline),
    /// Borzoi couldn't read or recognise the `.nupkg.metadata` file that
    /// marks a completed installation.
    CommitMarker,
}

impl fmt::Display for PackageMetadataDecline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PackageMetadataDecline::Nuspec(decline) => decline.fmt(f),
            PackageMetadataDecline::CommitMarker => {
                f.write_str("Borzoi couldn't verify the .nupkg.metadata file")
            }
        }
    }
}

/// The packages and any predicted warnings for one target framework.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFramework {
    /// The framework alias as written in the spec, for example `net8.0`.
    pub target_alias: String,
    pub framework: NuGetFramework,
    /// The selected package versions, including transitive dependencies.
    pub closure: ResolvedPackageClosure,
    /// Warning codes NuGet would report after applying the project's
    /// `noWarn`. An empty set means no warnings. `None` means Borzoi couldn't
    /// predict the set exactly, for example because a dependency suppresses
    /// its own warnings.
    pub warnings: Option<BTreeSet<NuGetLogCode>>,
}

/// Find the package versions NuGet would select for every target framework
/// of one project. Results follow the order in the spec. If any framework
/// fails, the whole call returns [`DgSpecResolveDecline`].
///
/// For example, suppose a project targets both `net8.0` and `net10.0`. The
/// packages folder has everything `net10.0` needs, but lacks a targeting
/// pack that `net8.0` requests as a download. You get an error for that
/// download and no partial result for `net10.0`.
///
/// Pass the graph from [`parse_dgspec`](super::parse_dgspec) and the exact
/// `projectUniqueName` of the project to restore. Its `restore` entry must
/// be the only one, though the graph can include projects it references.
/// Supply the [`NuGetIdentity`] and the complete environment the restore
/// would run under. For example, `DOTNET_CLI_HOME` can change which user
/// configuration files NuGet loads.
///
/// This function reads the packages folder at `packagesPath`, the project's
/// and user's configuration files, and any local sources NuGet might
/// consult. It checks that the specified lock file is absent. It doesn't
/// contact feeds or write an assets file.
pub fn resolve_dgspec(
    nuget: &NuGetIdentity,
    spec: &DependencyGraphSpec,
    project: &str,
    environment: &BTreeMap<OsString, OsString>,
) -> Result<Vec<ResolvedFramework>, DgSpecResolveDecline> {
    if !nuget.is_verified() {
        return Err(DgSpecResolveDecline::UnverifiedNuGet {
            identity: nuget.clone(),
        });
    }
    check_environment(environment)
        .map_err(|decline| DgSpecResolveDecline::Environment { decline })?;
    let package_spec = spec
        .projects
        .iter()
        .find(|candidate| candidate.restore.project_unique_name == project)
        .filter(|_| spec.restore.iter().any(|restored| restored == project))
        .ok_or_else(|| DgSpecResolveDecline::ProjectNotRestored {
            project: project.to_owned(),
        })?;

    // Every project of the spec is admitted on the same terms: the referenced
    // ones are restored with this one (their restore metadata is validated
    // with its), and their frameworks are walked as nodes of its graph.
    let mut fields = unmodelled_fields(package_spec);
    for other in spec
        .projects
        .iter()
        .filter(|other| !std::ptr::eq(*other, package_spec))
    {
        fields.extend(unmodelled_fields(other));
    }
    // NuGet validates the whole graph before restoring any of it, so another
    // entry in the restore list, or a project no reference reaches, can fail
    // this one's restore for a reason outside its graph. The spec `restore.rs`
    // generates restores the entry alone and holds exactly the projects its
    // references reach.
    if spec.restore.len() != 1 || !every_project_is_reached(spec, package_spec) {
        fields.insert(UnmodelledField::OtherProjects);
    }
    // A project's name is its identity in NuGet's graph: each referenced
    // project's must be a package id (which is what the walk compares), and no
    // two projects, the restored one included, may share one.
    if !project_names_are_distinct_ids(spec, package_spec) {
        fields.insert(UnmodelledField::ProjectName);
    }
    if !fields.is_empty() {
        return Err(DgSpecResolveDecline::Unmodelled { fields });
    }
    let Some(packages_path) = package_spec.restore.packages_path.as_deref() else {
        unreachable!("an absent packages path is an unmodelled field")
    };

    let not_pruned = not_pruned_warning(&package_spec.frameworks);
    package_spec
        .frameworks
        .iter()
        .map(|framework| {
            let context = target_context(framework);
            let FrameworkGraph {
                graph,
                warnings_predictable,
            } = project_graph(spec, package_spec, framework, &context)?;
            let closure = resolve_graph(
                Path::new(packages_path),
                &framework.framework,
                &context,
                &graph,
            )
            .map_err(|decline| DgSpecResolveDecline::Resolve {
                target_alias: framework.target_alias.clone(),
                decline: Box::new(decline),
            })?;
            check_downloads(Path::new(packages_path), framework)?;
            check_metadata(
                nuget,
                Path::new(packages_path),
                &framework.target_alias,
                &closure,
            )?;
            check_sources(
                Path::new(packages_path),
                &package_spec.restore.sources,
                &framework.target_alias,
                &framework.framework,
                &context,
                &graph,
                &closure,
            )?;
            check_compatibility(
                Path::new(packages_path),
                &framework.target_alias,
                &framework.framework,
                &context.asset_target_fallback,
                &closure,
            )?;
            let warnings = if warnings_predictable {
                predicted_warnings(
                    Path::new(packages_path),
                    &package_spec.frameworks,
                    framework,
                    &context,
                    not_pruned,
                    &package_spec.restore.warning_properties,
                    &graph,
                    &closure,
                )?
            } else {
                None
            };
            let policy = &package_spec.restore.warning_properties;
            match &warnings {
                Some(codes) => {
                    if let Some(code) = codes
                        .iter()
                        .find(|code| warning_causes_failure(policy, code))
                    {
                        return Err(DgSpecResolveDecline::PromotedWarning {
                            target_alias: framework.target_alias.clone(),
                            code: Some(*code),
                        });
                    }
                }
                None if can_promote_warnings(policy) => {
                    return Err(DgSpecResolveDecline::PromotedWarning {
                        target_alias: framework.target_alias.clone(),
                        code: None,
                    });
                }
                None => {}
            }
            Ok(ResolvedFramework {
                target_alias: framework.target_alias.clone(),
                framework: framework.framework.clone(),
                closure,
                warnings,
            })
        })
        .collect()
}

/// Check each selected package for compile assets that match `framework`.
/// A package without compile assets can still be compatible, for example
/// when it contains only analyzers.
fn check_compatibility(
    packages: &Path,
    target_alias: &str,
    framework: &NuGetFramework,
    fallback: &[NuGetFramework],
    closure: &ResolvedPackageClosure,
) -> Result<(), DgSpecResolveDecline> {
    let takes = |candidate: &NuGetFramework| {
        NuGetFramework::is_compatible(framework, candidate)
            || fallback
                .iter()
                .any(|fallback| NuGetFramework::is_compatible(fallback, candidate))
    };
    for resolved in &closure.packages {
        let unproven =
            |decline: Option<AssetSelectionDecline>| DgSpecResolveDecline::CompatibilityUnproven {
                target_alias: target_alias.to_owned(),
                package: Box::new(resolved.identity.clone()),
                decline: decline.map(Box::new),
            };
        let package =
            read_installed_package(packages, resolved.identity.clone()).map_err(|source| {
                DgSpecResolveDecline::PackageRead {
                    target_alias: target_alias.to_owned(),
                    package: Box::new(resolved.identity.clone()),
                    source: Box::new(source),
                }
            })?;
        let files = list_package_files(&package.paths.package_dir)
            .map_err(|decline| unproven(Some(decline)))?;
        // Restore parses every folder in a framework position of its content
        // model and throws on one it cannot parse, whatever else the package
        // holds.
        if files.iter().any(|file| {
            framework_folder(file).is_some_and(|folder| content_model_framework(folder).is_err())
        }) {
            return Err(unproven(None));
        }
        // Root-level files are the package's bookkeeping (the nuspec, the
        // commit marker); assets are in folders.
        if !files.iter().any(|file| file.contains('/')) {
            continue;
        }
        let compile = select_compile_assets(&files, &package.nuspec, framework)
            .map_err(|decline| unproven(Some(decline)))?;
        if !compile.items.is_empty() {
            continue;
        }
        // Without compile assets, files under lib/ or ref/ can cause
        // NU1202. A build file in a matching fallback framework can trigger
        // NU1701. Other folders, such as build/MSBuildCore/, don't count
        // unless NuGet reads the name as a framework this project can use.
        let framework_specific = files.iter().any(|file| {
            let mut segments = file.split('/');
            let (Some(folder), Some(next), rest) =
                (segments.next(), segments.next(), segments.next())
            else {
                return false;
            };
            let named = |name: &str| folder.eq_ignore_ascii_case(name);
            if named("lib") || named("ref") {
                return true;
            }
            (named("build") || named("buildTransitive"))
                && rest.is_some()
                && matches!(content_model_framework(next), Ok(Some(candidate)) if takes(&candidate))
        });
        if framework_specific {
            return Err(unproven(None));
        }
    }
    Ok(())
}

/// Find the path component that names a target framework, if any.
/// For example, `lib/net8.0/A.dll` and `contentFiles/fs/net8.0/A.fs`
/// both give `net8.0`.
fn framework_folder(file: &str) -> Option<&str> {
    let segments: Vec<&str> = file.split('/').collect();
    let named = |index: usize, names: &[&str]| {
        segments
            .get(index)
            .is_some_and(|segment| names.iter().any(|name| segment.eq_ignore_ascii_case(name)))
    };
    let at = |index: usize| (segments.len() > index + 1).then(|| segments[index]);
    if named(
        0,
        &[
            "lib",
            "ref",
            "build",
            "buildTransitive",
            "tools",
            "embed",
            "analyzers",
        ],
    ) {
        at(1)
    } else if named(0, &["contentFiles"]) {
        at(2)
    } else if named(0, &["runtimes"]) && named(2, &["lib", "nativeassets"]) {
        at(3)
    } else {
        None
    }
}

/// Check that each requested download specifies an exact installed version.
fn check_downloads(
    packages: &Path,
    framework: &TargetFrameworkInformation,
) -> Result<(), DgSpecResolveDecline> {
    // Restore checks only that a download exists. It doesn't validate
    // the package type, minimum client version or marker contents here.
    let downloads = framework
        .download_dependencies
        .iter()
        .flat_map(|DownloadDependency { id, ranges }| ranges.iter().map(move |range| (id, range)));
    for (id, range) in downloads {
        let unavailable = || DgSpecResolveDecline::DownloadUnavailable {
            target_alias: framework.target_alias.clone(),
            id: id.clone(),
            range: Box::new(range.clone()),
        };
        // A floating range consults the sources whatever its bounds.
        let exact = match (range.min_version(), range.max_version()) {
            (Some(min), Some(max))
                if !range.is_floating()
                    && range.is_min_inclusive()
                    && range.is_max_inclusive()
                    && min.eq_strict(max) =>
            {
                min.clone()
            }
            _ => return Err(unavailable()),
        };
        let paths = PackagePaths::new(packages, &PackageIdentity::new(id.clone(), exact));
        let present = matches!(paths.is_committed(), Ok(true))
            && matches!(paths.nuspec_path.try_exists(), Ok(true));
        if !present {
            return Err(unavailable());
        }
    }
    Ok(())
}

/// Check the `.nuspec` file and installation marker for every version NuGet
/// may read while choosing the packages.
fn check_metadata(
    nuget: &NuGetIdentity,
    packages: &Path,
    target_alias: &str,
    closure: &ResolvedPackageClosure,
) -> Result<(), DgSpecResolveDecline> {
    for identity in &closure.examined {
        let package = read_installed_package(packages, identity.clone()).map_err(|source| {
            DgSpecResolveDecline::PackageRead {
                target_alias: target_alias.to_owned(),
                package: Box::new(identity.clone()),
                source: Box::new(source),
            }
        })?;
        // Even a version NuGet won't select can fail the restore, for
        // example if it requires a newer client.
        let declined = |decline: PackageMetadataDecline| DgSpecResolveDecline::PackageMetadata {
            target_alias: target_alias.to_owned(),
            package: Box::new(identity.clone()),
            decline,
        };
        let bytes = crate::regular_file::read(&package.paths.nuspec_path).map_err(|source| {
            DgSpecResolveDecline::PackageRead {
                target_alias: target_alias.to_owned(),
                package: Box::new(identity.clone()),
                source: Box::new(PackageReadError::Io {
                    path: package.paths.nuspec_path.clone(),
                    source,
                }),
            }
        })?;
        nuspec_is_admitted(&bytes, identity, nuget)
            .map_err(|decline| declined(PackageMetadataDecline::Nuspec(decline)))?;
        if !commit_marker_is_admitted(&package.paths.metadata_path) {
            return Err(declined(PackageMetadataDecline::CommitMarker));
        }
    }
    Ok(())
}

/// Check that no local source could affect NuGet's choice of package versions.
fn check_sources(
    packages: &Path,
    sources: &[String],
    target_alias: &str,
    framework: &NuGetFramework,
    context: &TargetContext,
    graph: &ProjectGraph,
    closure: &ResolvedPackageClosure,
) -> Result<(), DgSpecResolveDecline> {
    // Transitive pinning looks a pinned edge up at its central version; every
    // central version is taken, which may decline more than restore reads.
    let mut edges: Vec<(PackageId, VersionRange)> = graph
        .package_edges()
        .chain(graph.transitive_pinning.iter().flatten())
        .map(|(id, range)| (id.clone(), range.clone()))
        .collect();
    for identity in &closure.examined {
        let package = read_installed_package(packages, identity.clone()).map_err(|source| {
            DgSpecResolveDecline::PackageRead {
                target_alias: target_alias.to_owned(),
                package: Box::new(identity.clone()),
                source: Box::new(source),
            }
        })?;
        for dependency in context.dependencies(&package.nuspec, framework) {
            if let Some(range) = dependency.version_range {
                edges.push((dependency.id, range));
            }
        }
    }
    // If the inclusive lower bound is installed, NuGet takes it. Otherwise
    // it looks for the lowest suitable version across all sources, including
    // the packages folder. A source can therefore change even a successful
    // lookup in the cache.
    let mut consulted: BTreeSet<String> = BTreeSet::new();
    for (id, range) in &edges {
        let installed_bound = match range.min_version() {
            Some(bound) if range.is_min_inclusive() => {
                let paths =
                    PackagePaths::new(packages, &PackageIdentity::new(id.clone(), bound.clone()));
                paths
                    .is_committed()
                    .map_err(|source| DgSpecResolveDecline::PackageRead {
                        target_alias: target_alias.to_owned(),
                        package: Box::new(PackageIdentity::new(id.clone(), bound.clone())),
                        source: Box::new(PackageReadError::Io {
                            path: paths.metadata_path.clone(),
                            source,
                        }),
                    })?
            }
            _ => false,
        };
        if !installed_bound {
            consulted.insert(id.as_str().to_ascii_lowercase());
        }
    }
    if consulted.is_empty() {
        return Ok(());
    }
    for source in sources {
        let declined = |entry: Option<String>| DgSpecResolveDecline::SourceHoldsPackage {
            target_alias: target_alias.to_owned(),
            source: source.clone(),
            entry,
        };
        // Restore consults every source for such a package and fails
        // (`NU1301`) on one it cannot read, a missing folder included.
        let Ok(entries) = std::fs::read_dir(source) else {
            return Err(declined(None));
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return Err(declined(None));
            };
            // A local source stores <id> folders or <id>.<version>.nupkg
            // files. An ID that starts with another ID plus a dot may
            // trigger a conservative refusal here.
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if consulted
                .iter()
                .any(|id| name == *id || name.starts_with(&format!("{id}.")))
            {
                return Err(declined(Some(
                    entry.file_name().to_string_lossy().into_owned(),
                )));
            }
        }
    }
    Ok(())
}

/// Can NuGet read this `.nupkg.metadata` file? Require a string `contentHash`
/// and accept only an optional `version` of 1 or 2 and an optional `source`
/// string or null alongside it. Reject duplicate keys.
fn commit_marker_is_admitted(marker: &Path) -> bool {
    let Ok(text) = crate::regular_file::read_to_string(marker) else {
        return false;
    };
    // The dgspec's reader, which keeps a repeated key: restore reads every
    // occurrence and throws on a bad one that a last-wins reader would drop.
    let Ok(super::json::Json::Object(members)) = super::json::parse(&text) else {
        return false;
    };
    let keys: BTreeSet<&str> = members.iter().map(|(key, _)| key.as_str()).collect();
    keys.len() == members.len()
        && keys.contains("contentHash")
        && members.iter().all(|(key, value)| {
            use super::json::Json;
            match (key.as_str(), value) {
                ("version", Json::Number(number)) => matches!(number.as_u64(), Some(1 | 2)),
                ("contentHash", Json::String(_)) => true,
                ("source", Json::String(_) | Json::Null) => true,
                _ => false,
            }
        })
}

/// Collect all the project's unsupported settings so the report can count
/// how many projects each setting affects.
fn unmodelled_fields(spec: &PackageSpec) -> BTreeSet<UnmodelledField> {
    // Destructure the whole spec so a new field requires a decision here.
    // Each field either affects resolution, is harmless for the supported
    // inputs, or gives a reason to decline.
    let mut fields = BTreeSet::new();
    let mut decline = |field: UnmodelledField| {
        fields.insert(field);
    };

    let PackageSpec {
        // The project's own package version: the root of the graph, which no
        // package resolves to unless it shares the project's name, which the
        // resolver declines (`ResolveDecline::DependencyNamesAProject`); a
        // referenced project's is what a reference to it settles on.
        version: _,
        is_default_version: _,
        restore,
        frameworks,
    } = spec;

    let ProjectRestoreMetadata {
        // How the spec names the project; `resolve_dgspec` looks it up by it,
        // and restore requires it.
        project_unique_name,
        project_name,
        // Where the project and its outputs are, not what it resolves; but
        // restore requires them.
        project_path,
        output_path,
        packages_path,
        sources,
        fallback_folders,
        // NuGet loads its settings from these files, and a file it cannot load
        // fails the restore. See `config_is_admitted`.
        config_file_paths,
        frameworks: restore_frameworks,
        // Names, and whether there is more than one framework; restore
        // requires them to match the frameworks.
        original_target_frameworks,
        cross_targeting: _,
        // Whether content files are written into the project's output.
        skip_content_file_write: _,
        // Applied to the warnings Borzoi predicts, after resolving.
        warning_properties: _,
        restore_lock_properties,
        central_package_versions_enabled,
        // Modelled on the restored project (`project_graph`); a referenced
        // project's is never read.
        central_package_transitive_pinning_enabled: _,
        restore_audit_properties,
        // Graded by the differential, whose generator varies it.
        sdk_analysis_level: _,
        using_microsoft_net_sdk,
    } = restore;

    let present = |value: &Option<String>| value.as_deref().is_some_and(|v| !v.is_empty());
    // A path restore can use: present, and without control characters (NuGet
    // throws on a NUL).
    let path_admitted = |value: &Option<String>| {
        present(value)
            && value
                .as_deref()
                .is_some_and(|v| !v.chars().any(char::is_control))
    };
    if !present(project_name) {
        decline(UnmodelledField::ProjectName);
    }
    // An alias in the vocabulary the SDK writes (NuGet refuses path separators
    // and non-ASCII characters, `NU1019`), once per list ignoring case, as
    // NuGet compares them.
    let aliases_admitted = |aliases: &[&str]| {
        let distinct: BTreeSet<String> = aliases
            .iter()
            .map(|alias| alias.to_ascii_lowercase())
            .collect();
        distinct.len() == aliases.len()
            && aliases.iter().all(|alias| {
                !alias.is_empty()
                    && alias
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            })
    };
    let original: Vec<&str> = original_target_frameworks
        .iter()
        .map(String::as_str)
        .collect();
    let aliases: Vec<&str> = frameworks.iter().map(|f| f.target_alias.as_str()).collect();
    let restore_aliases: Vec<&str> = restore_frameworks
        .iter()
        .map(|f| f.target_alias.as_str())
        .collect();
    fn as_set<'a>(aliases: &[&'a str]) -> BTreeSet<&'a str> {
        aliases.iter().copied().collect()
    }
    // The SDK writes a project's unique name as its path, an absolute one.
    // NuGet looks projects up by unique name and by name in one table, so a
    // unique name that is not a path could be another project's name.
    if project_unique_name.is_empty()
        || !path_admitted(project_path)
        || project_path.as_deref() != Some(project_unique_name.as_str())
        || !Path::new(project_unique_name).is_absolute()
        || !path_admitted(output_path)
        || !aliases_admitted(&original)
        || !aliases_admitted(&aliases)
        || !aliases_admitted(&restore_aliases)
        || as_set(&original) != as_set(&aliases)
        || as_set(&restore_aliases) != as_set(&aliases)
        || frameworks
            .iter()
            .map(|f| f.framework.short_folder_name())
            .collect::<BTreeSet<_>>()
            .len()
            != frameworks.len()
        // Restore validates every framework of every project in the spec
        // as specific (`SpecValidationUtility.ValidateFrameworks`), the
        // ones it never walks included.
        || frameworks
            .iter()
            .any(|f| !f.framework.is_specific_framework())
        || restore_frameworks
            .iter()
            .any(|f| !f.framework.is_specific_framework())
        // The SDK writes each restore-metadata entry as its alias's
        // framework. NuGet's releases select a framework's project
        // references by alias or by framework name, which agree only then.
        || restore_frameworks.iter().any(|restore_framework| {
            !frameworks.iter().any(|f| {
                f.target_alias
                    .eq_ignore_ascii_case(&restore_framework.target_alias)
                    && f.framework == restore_framework.framework
            })
        })
    {
        decline(UnmodelledField::RequiredMetadata);
    }
    if !path_admitted(packages_path) {
        decline(UnmodelledField::PackagesPath);
    }
    if !sources.iter().all(|source| is_local_absolute_path(source)) {
        decline(UnmodelledField::Sources);
    }
    if !fallback_folders.is_empty() {
        decline(UnmodelledField::FallbackFolders);
    }
    if !config_file_paths
        .iter()
        .all(|path| config_is_admitted(Path::new(path)))
    {
        decline(UnmodelledField::Config);
    }

    if !lock_file_is_off(restore_lock_properties) {
        decline(UnmodelledField::LockFile);
    }
    // Central package management moves no direct reference's closure: the
    // SDK writes each centrally managed dependency's range into the spec, and
    // restore resolves that range, whatever the central entry or a
    // `versionOverride` says. It does fail the restore on a dependency not
    // centrally managed (`NU1008`), on an implicit reference, managed or not
    // (`NU1009`), and on a floating central version (`NU1011`). Transitive
    // pinning, which restore reads only under central package management and
    // only on the restored project, raises transitive packages to their
    // central versions; `project_graph` hands those to the resolver.
    if !audit_is_off(restore_audit_properties.as_ref()) {
        decline(UnmodelledField::Audit);
    }
    if !*using_microsoft_net_sdk {
        decline(UnmodelledField::NotMicrosoftNetSdk);
    }

    for restore_framework in restore_frameworks {
        let RestoreFrameworkInfo {
            target_alias: _,
            framework: _,
            project_references,
        } = restore_framework;
        for reference in project_references {
            let ProjectRestoreReference {
                // The reference, which `project_graph` resolves to a project
                // of the spec, or declines.
                project_unique_name: _,
                // The name restore gives a reference to a project the spec
                // does not hold, which declines before it is needed.
                project_path: _,
                // Which of the referenced project's assets flow; not which
                // packages are in the graph. Graded by the differential,
                // whose generator varies them.
                include_assets: _,
                exclude_assets: _,
                // `All` leaves the reference out of the graph when this
                // project is itself reached as a reference (`project_graph`);
                // anything else is inert like the two above.
                private_assets: _,
            } = reference;
        }
    }

    if frameworks.is_empty() {
        decline(UnmodelledField::NoFrameworks);
    }
    for framework in frameworks {
        let TargetFrameworkInformation {
            target_alias: _,
            // Checked by the resolver, which declines one it does not model.
            framework: _,
            dependencies,
            imports,
            asset_target_fallback,
            // Whether restore warns (NU1701) when it takes a package's assets
            // through the fallback list, which Borzoi declines before then (its
            // compatibility check admits only assets for the framework itself);
            // taking a dependency group through it logs nothing.
            warn: _,
            // Checked for presence after resolving (`check_downloads`).
            download_dependencies: _,
            central_package_versions,
            // A framework reference adds no package to the closure; what it
            // takes out of it is `packagesToPrune`, which declines.
            framework_references,
            packages_to_prune,
            // Read only for runtime-specific targets, which the spec does not
            // request (its `runtimes` key declines in the parser).
            runtime_identifier_graph_path: _,
        } = framework;

        for dependency in dependencies {
            let LibraryDependency {
                // The requirement itself.
                id: _,
                range: _,
                target,
                // Which of the package's assets the project consumes, and which
                // flow on to projects that reference this one. Neither decides
                // which packages are in this project's graph; graded by the
                // differential, whose generator varies them.
                include: _,
                suppress_parent: _,
                // Silences warnings, so can only turn a failure into success.
                no_warn: _,
                // Inert outside central package management (graded by the
                // differential, whose generator varies it); under it, restore
                // fails on an implicit reference (`NU1009`).
                auto_referenced,
                version_centrally_managed,
                // Outputs of restore for the build, not inputs to resolution.
                generate_path_property: _,
                aliases: _,
                version_override,
            } = dependency;
            if *target != LibraryDependencyTarget::PACKAGE {
                decline(UnmodelledField::DependencyTarget);
            }
            let managed_as_restore_requires = if *central_package_versions_enabled {
                *version_centrally_managed
                    && !*auto_referenced
                    && version_override
                        .as_ref()
                        .is_none_or(|range| !range.is_floating())
            } else {
                !*version_centrally_managed && version_override.is_none()
            };
            if !managed_as_restore_requires {
                decline(UnmodelledField::CentralPackageManagement);
            }
        }
        if !imports.is_empty() && !*asset_target_fallback {
            decline(UnmodelledField::PackageTargetFallback);
        }
        for entry in central_package_versions {
            let PackageRangeEntry { id: _, range } = entry;
            if !*central_package_versions_enabled || range.is_floating() {
                decline(UnmodelledField::CentralPackageManagement);
            }
        }
        for reference in framework_references {
            let FrameworkReference {
                name: _,
                private_assets: _,
            } = reference;
        }
        // Restore prunes by each entry's upper bound (see `TargetContext`); an
        // entry without one, or a floating one, is not modelled.
        for entry in packages_to_prune {
            let PackageRangeEntry { id: _, range } = entry;
            if range.max_version().is_none() || range.is_floating() {
                decline(UnmodelledField::PackagesToPrune);
            }
        }
    }

    fields
}

/// Can we verify that NuGet would load this configuration? We support
/// `packageSources` and `disabledPackageSources` lists of `add` and `clear`
/// elements. Other sections can introduce validation rules we don't check.
pub(super) fn config_is_admitted(path: &Path) -> bool {
    fn trimmed_and_present(value: &str) -> bool {
        !value.is_empty() && value.trim() == value
    }
    let Ok(text) = crate::regular_file::read_to_string(path) else {
        return false;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let Ok(document) = roxmltree::Document::parse(text) else {
        return false;
    };
    let root = document.root_element();
    /// The element children of `node`, or `None` if it holds text.
    fn elements<'a, 'input>(
        node: roxmltree::Node<'a, 'input>,
    ) -> Option<Vec<roxmltree::Node<'a, 'input>>> {
        let mut elements = Vec::new();
        for child in node.children().filter(|child| !child.is_comment()) {
            if child.is_element() {
                elements.push(child);
            } else if child.text().is_some_and(|text| !text.trim().is_empty()) {
                return None;
            }
        }
        Some(elements)
    }
    let plain = |node: roxmltree::Node<'_, '_>| node.tag_name().namespace().is_none();
    let attributes_are = |node: roxmltree::Node<'_, '_>, allowed: &[&str]| {
        node.attributes()
            .all(|attribute| attribute.namespace().is_none() && allowed.contains(&attribute.name()))
    };
    let entry_admitted = |entry: roxmltree::Node<'_, '_>, extra: &[&str]| {
        if !plain(entry) || !elements(entry).is_some_and(|children| children.is_empty()) {
            return false;
        }
        match entry.tag_name().name() {
            "clear" => entry.attributes().next().is_none(),
            "add" => {
                let mut allowed = vec!["key", "value"];
                allowed.extend_from_slice(extra);
                attributes_are(entry, &allowed)
                    && entry.attribute("key").is_some_and(trimmed_and_present)
                    && entry.attribute("value").is_some_and(trimmed_and_present)
            }
            _ => false,
        }
    };
    plain(root)
        && root.tag_name().name() == "configuration"
        && root.attributes().next().is_none()
        && elements(root).is_some_and(|sections| {
            sections.into_iter().all(|section| {
                let extra: &[&str] = match section.tag_name().name() {
                    "packageSources" => &["protocolVersion"],
                    "disabledPackageSources" => &[],
                    _ => return false,
                };
                plain(section)
                    && section.attributes().next().is_none()
                    && elements(section).is_some_and(|entries| {
                        entries.into_iter().all(|e| entry_admitted(e, extra))
                    })
            })
        })
}

/// A source the resolver admits: a local folder named by an absolute path.
fn is_local_absolute_path(source: &str) -> bool {
    !source.contains("://") && Path::new(source).is_absolute()
}

/// The warning codes restore logs for one framework's graph, after the
/// project's `noWarn`, or `None` when Borzoi cannot say exactly.
///
/// Within the envelope the resolver commits in, restore fails rather than warns
/// on everything else the resolver models (a downgrade, a conflict, a missing
/// package), and the inputs that would make it warn otherwise (a missing lower
/// bound, a fallback-selected asset, pruning, audit) decline before here. What
/// is left is `NU1608`: a package in the closure depends on a range whose
/// upper bound the version the graph settled on for that dependency exceeds,
/// which happens when a nearer edge (a direct reference, typically) eclipses
/// the dependency with a higher version. A settled version below a range's
/// lower bound logs nothing. And on `net10.0` there is `NU1510`: a direct
/// reference the prune list covers, which restore keeps but warns about.
///
/// A dependency's own `noWarn` suppresses warnings attributed to it, and Borzoi
/// does not model which warnings those are, so a framework with one predicts
/// `None`. The differential holds every `Some` prediction to equal the codes
/// NuGet logs.
#[allow(clippy::too_many_arguments)]
fn predicted_warnings(
    packages: &Path,
    project_frameworks: &[TargetFrameworkInformation],
    framework: &TargetFrameworkInformation,
    context: &TargetContext,
    not_pruned: NotPrunedWarning,
    policy: &WarningProperties,
    graph: &ProjectGraph,
    closure: &ResolvedPackageClosure,
) -> Result<Option<BTreeSet<NuGetLogCode>>, DgSpecResolveDecline> {
    if framework
        .dependencies
        .iter()
        .any(|dependency| !dependency.no_warn.is_empty())
    {
        return Ok(None);
    }
    let outside_constraint = NuGetLogCode::parse("NU1608").expect("NU1608 is a NuGet log code");
    let selected = |id: &PackageId| {
        closure
            .packages
            .iter()
            .find(|package| package.identity.id == *id)
            .map(|package| &package.identity.version)
    };
    // Above the upper bound only: a version below the lower bound, which a
    // nearer edge can also settle on, logs nothing.
    let above = |range: &VersionRange, version: &NuGetVersion| {
        range.max_version().is_some_and(|max| {
            if range.is_max_inclusive() {
                version > max
            } else {
                version >= max
            }
        })
    };
    let mut codes = BTreeSet::new();
    for resolved in &closure.packages {
        let package =
            read_installed_package(packages, resolved.identity.clone()).map_err(|source| {
                DgSpecResolveDecline::PackageRead {
                    target_alias: framework.target_alias.clone(),
                    package: Box::new(resolved.identity.clone()),
                    source: Box::new(source),
                }
            })?;
        for dependency in &context.dependencies(&package.nuspec, &framework.framework) {
            let (Some(range), Some(version)) =
                (dependency.version_range.as_ref(), selected(&dependency.id))
            else {
                continue;
            };
            if above(range, version) {
                codes.insert(outside_constraint);
            }
        }
    }
    // A referenced project's package edges are edges of the graph too, bounded
    // above like a package's. (The root's own are direct references, which
    // settle on their own lower bound or fail the restore.)
    for project in &graph.projects {
        for edge in &project.edges {
            if edge.target != EdgeTarget::Package || context.covers(&edge.id, &edge.range) {
                continue;
            }
            if let Some(version) = selected(&edge.id)
                && above(&edge.range, version)
            {
                codes.insert(outside_constraint);
            }
        }
    }
    // Restore's lower-bound warnings (`UnexpectedDependencyMessages`), in the
    // order it checks them, each package warned about once:
    // - `NU1604`: a direct package dependency of the project, in any of its
    //   frameworks, without an inclusive lower bound;
    // - `NU1602`/`NU1603`: a package of the final graph that did not resolve
    //   to an inclusive lower bound of the range chosen for it, because the
    //   range has none (`NU1602`) or it is not installed (`NU1603`).
    // Its `NU1601` (a direct dependency resolved above its inclusive lower
    // bound) cannot follow: a direct reference's own edge is the first the
    // flattening meets for its package, so `NU1603` has covered it.
    let code = |code: &str| NuGetLogCode::parse(code).expect("a NuGet log code");
    let missing_lower_bound = |range: &VersionRange| {
        !range.is_floating() && (!range.is_min_inclusive() || !range.has_lower_bound())
    };
    let mut warned: BTreeSet<PackageId> = BTreeSet::new();
    for project_framework in project_frameworks {
        for dependency in &project_framework.dependencies {
            if missing_lower_bound(&dependency.range) {
                warned.insert(dependency.id.clone());
                if project_framework.target_alias == framework.target_alias {
                    codes.insert(code("NU1604"));
                }
            }
        }
    }
    for resolved in &closure.resolved_dependencies {
        if resolved.range.is_floating() || warned.contains(&resolved.id) {
            continue;
        }
        // NuGet's version identity compares release labels as strings
        // (`VersionComparer.Equals`), where its ordering compares them as
        // numbers: `1.0.0--0` orders with `1.0.0-0` and is not it.
        if resolved.range.is_min_inclusive()
            && resolved
                .range
                .min_version()
                .is_some_and(|bound| bound.eq_strict(&resolved.version))
        {
            continue;
        }
        codes.insert(code(if missing_lower_bound(&resolved.range) {
            "NU1602"
        } else {
            "NU1603"
        }));
        warned.insert(resolved.id.clone());
    }
    match not_pruned {
        NotPrunedWarning::Never => {}
        NotPrunedWarning::Logged => {
            codes.insert(code("NU1510"));
        }
        NotPrunedWarning::Unknown => return Ok(None),
    }
    codes.retain(|code| !policy.no_warn.contains(code));
    Ok(Some(codes))
}

/// Whether restore warns `NU1510` (a direct reference the prune list covers,
/// which it keeps) for a project's frameworks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotPrunedWarning {
    /// For none of them.
    Never,
    /// For the project's one framework.
    Logged,
    /// Not predicted exactly.
    Unknown,
}

/// When restore warns `NU1510`, as far as it is graded. Restore enables the
/// warning when any target framework is `net10.0` or later, and decides it
/// across the project's frameworks together. Only a single-framework project
/// is graded: `net10.0` with a covered direct reference warns, no earlier
/// framework does whatever `SdkAnalysisLevel` says, and anything else that
/// could warn (several frameworks, one of them `net10.0`, with a covered
/// reference; a `.NETCoreApp` after 10) is not predicted exactly.
fn not_pruned_warning(frameworks: &[TargetFrameworkInformation]) -> NotPrunedWarning {
    let core_major = |framework: &NuGetFramework| {
        (framework.framework() == ".NETCoreApp")
            .then(|| {
                framework
                    .version_string()
                    .split('.')
                    .next()
                    .and_then(|major| major.parse::<u32>().ok())
            })
            .flatten()
    };
    let majors: Vec<Option<u32>> = frameworks
        .iter()
        .map(|framework| core_major(&framework.framework))
        .collect();
    if majors
        .iter()
        .any(|major| major.is_some_and(|major| major > 10))
    {
        return NotPrunedWarning::Unknown;
    }
    let covered = frameworks.iter().any(|framework| {
        let context = target_context(framework);
        framework
            .dependencies
            .iter()
            .any(|dependency| context.covers(&dependency.id, &dependency.range))
    });
    match (majors.contains(&Some(10)), covered, frameworks.len()) {
        (true, true, 1) => NotPrunedWarning::Logged,
        (true, true, _) => NotPrunedWarning::Unknown,
        _ => NotPrunedWarning::Never,
    }
}

/// One framework's graph, and whether Borzoi can predict its warnings.
struct FrameworkGraph {
    graph: ProjectGraph,
    /// `false` where a referenced project carries something whose warnings
    /// Borzoi does not model: a dependency with its own `noWarn`, a suppressed
    /// edge, or a project reference the root's prune list covers (`NU1511`
    /// on `net10.0` and later).
    warnings_predictable: bool,
}

/// The graph `framework` of `root` resolves: the root's edges, and every
/// project a chain of references from it reaches, each as the node NuGet
/// walks for it.
///
/// NuGet walks a referenced project's framework nearest the root's
/// (`PackageSpec.GetTargetFramework`); one it reaches only through the
/// root's fallback list, or not at all (`NU1201`), declines. A project's edges
/// are its dependencies for that framework, with `PrivateAssets="All"` and the
/// ones its own prune list covers suppressed
/// (`PackageSpecReferenceDependencyProvider.GetSpecDependencies`), then its
/// project references for that framework, each as `[version, )` of the
/// referenced project and overriding a same-named package dependency
/// (`GetDependenciesFromSpecRestoreMetadata`). A reference to a project the
/// spec does not hold declines (`NU1105`).
fn project_graph(
    spec: &DependencyGraphSpec,
    root: &PackageSpec,
    framework: &TargetFrameworkInformation,
    context: &TargetContext,
) -> Result<FrameworkGraph, DgSpecResolveDecline> {
    let target_alias = &framework.target_alias;
    let mut warnings_predictable = true;
    // The edges of `project`'s framework `selected`, as a node of this graph.
    let mut edges_of = |project: &PackageSpec,
                        selected: &TargetFrameworkInformation,
                        is_root: bool|
     -> Result<Vec<ProjectEdge>, DgSpecResolveDecline> {
        let own_context = target_context(selected);
        // A referenced project's own `noWarn` suppresses warnings along the
        // paths it brings (`TransitiveNoWarnUtils`), which Borzoi does not model.
        if !is_root && !project.restore.warning_properties.no_warn.is_empty() {
            warnings_predictable = false;
        }
        let mut edges: Vec<ProjectEdge> = selected
            .dependencies
            .iter()
            .map(|dependency| {
                let suppressed = dependency.suppress_parent == LibraryIncludeFlags::ALL
                    || own_context.covers(&dependency.id, &dependency.range);
                if !is_root && (suppressed || !dependency.no_warn.is_empty()) {
                    warnings_predictable = false;
                }
                ProjectEdge {
                    id: dependency.id.clone(),
                    range: dependency.range.clone(),
                    target: EdgeTarget::Package,
                    suppressed,
                }
            })
            .collect();
        // The references are those of the restore metadata's framework
        // nearest `selected`'s (`PackageSpec.GetRestoreMetadataFramework`);
        // with none compatible, NuGet adds no reference.
        let restore_frameworks: Vec<NuGetFramework> = project
            .restore
            .frameworks
            .iter()
            .map(|candidate| candidate.framework.clone())
            .collect();
        let references = NuGetFramework::get_nearest(&selected.framework, &restore_frameworks)
            .map(|nearest| &project.restore.frameworks[nearest].project_references[..])
            .unwrap_or_default();
        for reference in references {
            let referenced =
                find_project(spec, &reference.project_unique_name).ok_or_else(|| {
                    DgSpecResolveDecline::ProjectReferenceMissing {
                        target_alias: target_alias.clone(),
                        project: reference.project_unique_name.clone(),
                    }
                })?;
            let name = project_id(referenced).expect("admitted: a project's name is a package id");
            let range = VersionRange::parse(&format!(
                "[{}, )",
                referenced.version.to_normalized_string()
            ))
            .expect("a normalised version opens a range");
            let suppressed = reference.private_assets == LibraryIncludeFlags::ALL;
            if !is_root && suppressed {
                warnings_predictable = false;
            }
            if is_root && context.covers(&name, &range) {
                warnings_predictable = false;
            }
            edges.retain(|edge| !(edge.target == EdgeTarget::Package && edge.id == name));
            edges.push(ProjectEdge {
                id: name,
                range,
                target: EdgeTarget::Project,
                suppressed,
            });
        }
        Ok(edges)
    };

    let direct = edges_of(root, framework, true)?;
    let mut projects: Vec<ProjectNode> = Vec::new();
    // A reference back to the root is an edge of the graph (the resolver
    // declines it as a cycle), not a node to walk.
    let referenced = |edges: &[ProjectEdge]| -> Vec<&PackageSpec> {
        edges
            .iter()
            .filter(|edge| edge.target == EdgeTarget::Project)
            .map(|edge| project_named(spec, &edge.id).expect("the edge was made from the project"))
            .filter(|project| !std::ptr::eq(*project, root))
            .collect()
    };
    let mut queue: VecDeque<&PackageSpec> = referenced(&direct).into();
    while let Some(project) = queue.pop_front() {
        let name = project_id(project).expect("admitted: a project's name is a package id");
        if projects.iter().any(|node| node.name == name) {
            continue;
        }
        let candidates: Vec<NuGetFramework> = project
            .frameworks
            .iter()
            .map(|candidate| candidate.framework.clone())
            .collect();
        let nearest =
            NuGetFramework::get_nearest(&framework.framework, &candidates).ok_or_else(|| {
                DgSpecResolveDecline::ProjectIncompatible {
                    target_alias: target_alias.clone(),
                    project: project.restore.project_unique_name.clone(),
                }
            })?;
        let edges = edges_of(project, &project.frameworks[nearest], false)?;
        queue.extend(referenced(&edges));
        projects.push(ProjectNode {
            name,
            version: project.version.clone(),
            edges,
        });
    }
    // The spec's other projects, which another framework reaches: restore
    // knows them too, so a package edge may not carry their names.
    let other_projects: Vec<PackageId> = spec
        .projects
        .iter()
        .filter(|project| !std::ptr::eq(*project, root))
        .filter_map(project_id)
        .filter(|name| !projects.iter().any(|node| &node.name == name))
        .collect();
    // Restore pins only under central package management, by the restored
    // project's central versions for this framework.
    let transitive_pinning = (root.restore.central_package_versions_enabled
        && root.restore.central_package_transitive_pinning_enabled)
        .then(|| {
            framework
                .central_package_versions
                .iter()
                .map(|entry| (entry.id.clone(), entry.range.clone()))
                .collect()
        });
    Ok(FrameworkGraph {
        graph: ProjectGraph {
            root: project_id(root),
            direct,
            projects,
            other_projects,
            transitive_pinning,
        },
        warnings_predictable,
    })
}

/// The project of `spec` with unique name `unique_name`, compared as NuGet
/// compares them (ignoring ASCII case).
fn find_project<'a>(spec: &'a DependencyGraphSpec, unique_name: &str) -> Option<&'a PackageSpec> {
    spec.projects.iter().find(|project| {
        project
            .restore
            .project_unique_name
            .eq_ignore_ascii_case(unique_name)
    })
}

/// The project of `spec` whose name is `name`.
fn project_named<'a>(spec: &'a DependencyGraphSpec, name: &PackageId) -> Option<&'a PackageSpec> {
    spec.projects
        .iter()
        .find(|project| project_id(project).as_ref() == Some(name))
}

/// A project's name as a package id, or `None` when it is absent or not one.
fn project_id(project: &PackageSpec) -> Option<PackageId> {
    PackageId::parse(project.restore.project_name.as_deref()?).ok()
}

/// Whether every project of `spec` besides `root` is reached from `root` by a
/// chain of project references, through any framework.
fn every_project_is_reached(spec: &DependencyGraphSpec, root: &PackageSpec) -> bool {
    let mut reached: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<&PackageSpec> = VecDeque::from([root]);
    while let Some(project) = queue.pop_front() {
        if !reached.insert(project.restore.project_unique_name.to_ascii_lowercase()) {
            continue;
        }
        for restore_framework in &project.restore.frameworks {
            for reference in &restore_framework.project_references {
                if let Some(referenced) = find_project(spec, &reference.project_unique_name) {
                    queue.push_back(referenced);
                }
            }
        }
    }
    spec.projects
        .iter()
        .all(|project| reached.contains(&project.restore.project_unique_name.to_ascii_lowercase()))
}

/// Whether every project of `spec` is named by a package id (the root too,
/// once the spec holds another project or any project reference, since a
/// reference may name it), and no two share a name ignoring case.
fn project_names_are_distinct_ids(spec: &DependencyGraphSpec, root: &PackageSpec) -> bool {
    let references_exist = spec.projects.iter().any(|project| {
        project
            .restore
            .frameworks
            .iter()
            .any(|framework| !framework.project_references.is_empty())
    });
    let root_is_a_node = spec.projects.len() > 1 || references_exist;
    let mut names: BTreeSet<String> = BTreeSet::new();
    spec.projects.iter().all(|project| {
        let Some(name) = project.restore.project_name.as_deref() else {
            return false;
        };
        ((std::ptr::eq(project, root) && !root_is_a_node) || PackageId::parse(name).is_ok())
            && names.insert(name.to_ascii_lowercase())
    })
}

/// What a framework of the spec says about which dependencies each package
/// contributes: its asset-target fallback list, and its prune list as each
/// entry's upper bound (an entry without one declines before here).
fn target_context(framework: &TargetFrameworkInformation) -> TargetContext {
    TargetContext {
        asset_target_fallback: if framework.asset_target_fallback {
            framework.imports.clone()
        } else {
            Vec::new()
        },
        prune: framework
            .packages_to_prune
            .iter()
            .filter_map(|entry| Some((entry.id.clone(), entry.range.max_version()?.clone())))
            .collect(),
    }
}

/// Would treating `code` as an error cause the restore to fail?
/// If the policy both promotes and demotes this code, assume it could fail.
fn warning_causes_failure(policy: &WarningProperties, code: &NuGetLogCode) -> bool {
    let WarningProperties {
        all_warnings_as_errors,
        warnings_as_errors,
        no_warn,
        warnings_not_as_errors,
    } = policy;
    !no_warn.contains(code)
        && (warnings_as_errors.contains(code)
            || (*all_warnings_as_errors && !warnings_not_as_errors.contains(code)))
}

/// Could an unexpected warning cause the restore to fail?
fn can_promote_warnings(policy: &WarningProperties) -> bool {
    policy.all_warnings_as_errors || !policy.warnings_as_errors.is_empty()
}

/// Whether restore certainly ignores lock files: none is requested, locked mode
/// is off, and nothing exists at the lock file's stated path, which must be
/// absolute. (Without a stated path, NuGet looks beside the project, under a
/// name that depends on it.)
fn lock_file_is_off(lock: &RestoreLockProperties) -> bool {
    let RestoreLockProperties {
        restore_packages_with_lock_file,
        nuget_lock_file_path,
        restore_locked_mode,
    } = lock;
    let not_requested = restore_packages_with_lock_file
        .as_deref()
        .is_none_or(|value| value.eq_ignore_ascii_case("false"));
    // A relative path is NuGet's to resolve against the project, so only an
    // absolute one is checked.
    let absent = nuget_lock_file_path.as_deref().is_some_and(|path| {
        let path = Path::new(path);
        path.is_absolute() && matches!(path.try_exists(), Ok(false))
    });
    not_requested && !*restore_locked_mode && absent
}

/// Whether audit is explicitly off, which makes its level, mode and
/// suppressions inert.
fn audit_is_off(audit: Option<&RestoreAuditProperties>) -> bool {
    let Some(RestoreAuditProperties {
        enable_audit,
        audit_level: _,
        audit_mode: _,
        suppressed_advisories: _,
    }) = audit
    else {
        return false;
    };
    enable_audit
        .as_deref()
        .is_some_and(|value| value.eq_ignore_ascii_case("false"))
}

#[cfg(all(test, unix))]
mod fifo_tests {
    use super::*;
    use crate::package::{PackageId, PackageIdentity, PackageReadError, read_installed_package};
    use crate::regular_file::tests::{make_fifo, within_deadline};
    use crate::version::NuGetVersion;

    /// Where a package's commit marker, its nuspec or a config file is a
    /// FIFO, or a link to one, each reader declines without opening it: an
    /// open of a FIFO waits for a writer that never comes. Run under a
    /// deadline, so that an open fails the test rather than hangs it.
    #[test]
    fn a_fifo_where_a_file_is_read_declines() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().to_path_buf();
        make_fifo(&root.join("pipe"));
        std::os::unix::fs::symlink(root.join("pipe"), root.join("link")).unwrap();
        let package = |marker_is_fifo: bool| {
            let dir = root.join(format!("{marker_is_fifo}/fsharp.core/1.0.0"));
            std::fs::create_dir_all(&dir).unwrap();
            if marker_is_fifo {
                make_fifo(&dir.join(".nupkg.metadata"));
            } else {
                std::fs::write(dir.join(".nupkg.metadata"), r#"{"contentHash":""}"#).unwrap();
            }
            make_fifo(&dir.join("fsharp.core.nuspec"));
            dir.parent().unwrap().parent().unwrap().to_path_buf()
        };
        let (with_marker, with_fifo_marker) = (package(false), package(true));
        within_deadline("reading FIFOs", move || {
            for name in ["pipe", "link"] {
                assert!(!commit_marker_is_admitted(&root.join(name)), "{name}");
                assert!(!config_is_admitted(&root.join(name)), "{name}");
            }
            let identity = || {
                PackageIdentity::new(
                    PackageId::parse("FSharp.Core").unwrap(),
                    NuGetVersion::parse("1.0.0").unwrap(),
                )
            };
            let read = read_installed_package(&with_marker, identity());
            assert!(
                matches!(read, Err(PackageReadError::MissingNuspec { .. })),
                "{read:?}"
            );
            let read = read_installed_package(&with_fifo_marker, identity());
            assert!(
                matches!(read, Err(PackageReadError::NotInstalled { .. })),
                "{read:?}"
            );
        });
    }
}
