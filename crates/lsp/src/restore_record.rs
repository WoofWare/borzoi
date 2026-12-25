//! Whether a project is restored as it stands.
//!
//! A package adds properties and targets to the build of a project that
//! references it, through two files NuGet writes when it restores
//! (`P.fsproj.nuget.g.props` and `.targets`). An evaluation sees the packages of
//! the last restore. A build restores first, and so sees those the project names
//! now. [`RestoreDoubt`] says why the two may differ, from what the restore
//! recorded in `project.assets.json` and an evaluation of the project as a restore
//! evaluates it, without the files of packages:
//!
//! - The project's `PackageReference`s and `ProjectReference`s are those the
//!   restore was given, in id, version and assets, for the framework served.
//! - The same holds of every project the restore took packages through, and what
//!   it recorded of each is what that project's own restore did.
//! - The files the restore had the packages add are there.
//!
//! `FSharp.Core` adds nothing to a build, so it is left out of all this: a project
//! that references nothing else needs no restore, and one that an older SDK restored,
//! which asks for an older `FSharp.Core`, is not out of date for that.
//!
//! What else a restore depends on is not looked at: the feeds, `NuGet.Config`, a lock
//! file, and the packages the SDK asks for only while it restores. Where another
//! project's own restore ran after this one's, and that project had changed only which
//! assets of a package or project it passes on, this project's is out of date and
//! nothing says so.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::{self as msbuild_observed, Observer};
use borzoi_msbuild::{InexactUnset, ItemMetadataValue, ParsedProject, PropertyRead, ResolvedItem};
use borzoi_nuget::dgspec::LibraryIncludeFlags;
use borzoi_nuget::{NuGetFramework, PackageId, VersionRange};
use borzoi_verdict::Verdict;
use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::paths::lexically_normalize;
use crate::project_deferral::ReferencesUnknown;
use crate::workspace::{holds_escape, nuget_keeps_reference};

/// The global property under which a restore evaluates a project: the files NuGet
/// wrote then import nothing.
pub(crate) const FOR_RESTORE: (&str, &str) = ("ExcludeRestorePackageImports", "true");

/// Why a project may not be restored as it stands. Each names the project
/// (`of`) it is so of: the one asked about, or one it references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreDoubt {
    /// A file that every restore writes is not there.
    Missing { of: PathBuf, file: PathBuf },
    /// The last restore failed.
    Failed { of: PathBuf },
    /// The record is of a restore of another project, or of this one elsewhere.
    Elsewhere { of: PathBuf },
    /// The last restore was for other target frameworks.
    Framework { of: PathBuf },
    /// The last restore had not this package, or had it otherwise.
    Package { of: PathBuf, id: String },
    /// The last restore had not this project reference, or had it otherwise.
    Reference { of: PathBuf, to: PathBuf },
    /// A file a package adds to the build is not there.
    PackageFile { of: PathBuf, file: PathBuf },
    /// What the restore recorded cannot be read, or not surely.
    Unreadable { of: PathBuf, file: PathBuf },
    /// What the project references is not known.
    Unknown { of: PathBuf },
}

/// A package a project references.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Package {
    /// The range's normalized form.
    range: String,
    include: LibraryIncludeFlags,
    /// The assets not passed on to a project that references this one.
    private: LibraryIncludeFlags,
}

/// A reference to a project, as a restore reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reference {
    to: PathBuf,
    include: LibraryIncludeFlags,
    private: LibraryIncludeFlags,
}

/// What a project references, as its evaluation has it or as a restore
/// recorded it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct References {
    packages: BTreeMap<PackageId, Package>,
    /// The packages of a record that the SDK asked for. Some it asks for only while
    /// it restores, where no evaluation has them.
    implicit: BTreeSet<PackageId>,
    projects: Vec<Reference>,
}

/// What an evaluation of a project says about its restore.
#[derive(Debug)]
pub(crate) struct Restorable {
    project: PathBuf,
    /// The framework evaluated under.
    framework: Option<String>,
    /// `None` where the evaluation does not know them.
    references: Option<References>,
    /// Where a restore writes its files.
    directory: PropertyRead,
}

/// The files a restore wrote.
struct Written {
    assets: PathBuf,
    /// `project.nuget.cache`, which says whether it succeeded.
    cache: PathBuf,
}

#[derive(Deserialize)]
struct Cache {
    success: bool,
}

/// `project.assets.json`, as far as it is read here.
#[derive(Deserialize)]
struct Assets {
    /// What the restore came to, by framework, and by runtime too where the project
    /// names any (`net10.0/osx-arm64`).
    targets: BTreeMap<String, BTreeMap<String, Library>>,
    libraries: BTreeMap<String, Place>,
    #[serde(rename = "packageFolders")]
    package_folders: BTreeMap<PathBuf, IgnoredAny>,
    /// What it was given.
    project: Given,
}

#[derive(Deserialize)]
struct Library {
    #[serde(rename = "type")]
    kind: String,
    /// The framework of a project it was taken for.
    framework: Option<String>,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
    /// The files a package adds to the build.
    #[serde(default)]
    build: BTreeMap<PathBuf, IgnoredAny>,
}

#[derive(Deserialize)]
struct Place {
    path: Option<PathBuf>,
    #[serde(rename = "msbuildProject")]
    msbuild_project: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Given {
    restore: GivenProject,
    frameworks: BTreeMap<String, GivenFramework>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GivenProject {
    project_path: PathBuf,
    frameworks: BTreeMap<String, GivenProjects>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GivenProjects {
    #[serde(default)]
    project_references: BTreeMap<String, GivenReference>,
}

/// An asset list left out is its default.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GivenReference {
    project_path: PathBuf,
    include_assets: Option<String>,
    exclude_assets: Option<String>,
    private_assets: Option<String>,
}

/// Keyed, there and in [`GivenProject`], by the project's name for the framework.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GivenFramework {
    /// The framework, where its name is another.
    framework: Option<String>,
    target_alias: String,
    #[serde(default)]
    dependencies: BTreeMap<String, GivenPackage>,
    /// The packages the framework has itself, and up to which version.
    #[serde(default)]
    packages_to_prune: BTreeMap<String, String>,
}

/// The assets a package has are written less any that are excluded.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GivenPackage {
    target: String,
    version: String,
    include: Option<String>,
    suppress_parent: Option<String>,
    #[serde(default)]
    auto_referenced: bool,
}

/// The last restore of a project.
struct Record {
    file: PathBuf,
    assets: Assets,
}

/// Whether the package adds nothing to the build of a project that references it,
/// in any version: `FSharp.Core` ships assemblies and their documentation.
fn adds_nothing(id: &PackageId) -> bool {
    id.as_str().eq_ignore_ascii_case("FSharp.Core")
}

/// A package's or project's assets that a reference with these metadata has,
/// and those it keeps to itself.
fn assets(
    [include, exclude, private]: [Option<&str>; 3],
) -> Option<(LibraryIncludeFlags, LibraryIncludeFlags)> {
    let flags = |value: Option<&str>, default| match value {
        Some(value) if holds_escape(value) => None,
        value => LibraryIncludeFlags::of_metadata(value, default),
    };
    let include = flags(include, LibraryIncludeFlags::ALL)?;
    let exclude = flags(exclude, LibraryIncludeFlags::NONE)?;
    let private = flags(private, LibraryIncludeFlags::DEFAULT_SUPPRESS_PARENT)?;
    Some((include.without(exclude), private))
}

impl References {
    /// Those of an evaluation, where it knows them.
    fn evaluated(parsed: &ParsedProject, projects: &[ResolvedItem]) -> Option<References> {
        if parsed.package_references_uncertain || !parsed.global_package_references.is_empty() {
            return None;
        }
        let mut references = References::default();
        for item in &parsed.package_references {
            let id = PackageId::parse(&item.id).ok()?;
            if adds_nothing(&id) {
                continue;
            }
            let version = item.version.as_deref().filter(|text| !holds_escape(text))?;
            let (include, private) = assets([
                item.include_assets.as_deref(),
                item.exclude_assets.as_deref(),
                item.private_assets.as_deref(),
            ])?;
            let package = Package {
                range: VersionRange::parse(version).ok()?.to_normalized_string(),
                include,
                private,
            };
            if references.packages.insert(id, package).is_some() {
                return None;
            }
        }
        for item in projects {
            let known = |value: &'_ ItemMetadataValue| match value {
                ItemMetadataValue::Known(value) => Some(value.clone()),
                ItemMetadataValue::Unknown => None,
            };
            if item.unmodelled_reference_metadata {
                return None;
            }
            if let Some(kept) = known(&item.reference_output_assembly)?
                && !nuget_keeps_reference(&kept)?
            {
                continue;
            }
            let (include, exclude) = (known(&item.include_assets)?, known(&item.exclude_assets)?);
            let private = known(&item.private_assets)?;
            let (include, private) =
                assets([include.as_deref(), exclude.as_deref(), private.as_deref()])?;
            references.projects.push(Reference {
                to: item.include.clone(),
                include,
                private,
            });
        }
        Some(references)
    }

    /// Those the restore was given for a framework.
    fn recorded(framework: &GivenFramework, projects: &GivenProjects) -> Option<Self> {
        let flags = |text: &Option<String>, default| match text {
            Some(text) => LibraryIncludeFlags::of_record(text),
            None => Some(default),
        };
        let mut references = References::default();
        for (id, given) in &framework.dependencies {
            let id = PackageId::parse(id).ok()?;
            if given.target != "Package" {
                return None;
            }
            if adds_nothing(&id) {
                continue;
            }
            let package = Package {
                range: VersionRange::parse(&given.version)
                    .ok()?
                    .to_normalized_string(),
                include: flags(&given.include, LibraryIncludeFlags::ALL)?,
                private: flags(
                    &given.suppress_parent,
                    LibraryIncludeFlags::DEFAULT_SUPPRESS_PARENT,
                )?,
            };
            if given.auto_referenced {
                references.implicit.insert(id.clone());
            }
            references.packages.insert(id, package);
        }
        for given in projects.project_references.values() {
            let include = flags(&given.include_assets, LibraryIncludeFlags::ALL)?;
            let exclude = flags(&given.exclude_assets, LibraryIncludeFlags::NONE)?;
            references.projects.push(Reference {
                to: given.project_path.clone(),
                include: include.without(exclude),
                private: flags(
                    &given.private_assets,
                    LibraryIncludeFlags::DEFAULT_SUPPRESS_PARENT,
                )?,
            });
        }
        Some(references)
    }

    /// Whether a restore may add something to the build.
    fn need_restore(&self) -> bool {
        !self.projects.is_empty() || !self.packages.is_empty()
    }

    /// The first difference between what a project (`of`) references now and what
    /// its restore recorded.
    fn differ(&self, recorded: &Self, of: &Path, observer: &Observer) -> Option<RestoreDoubt> {
        let ids: BTreeSet<_> = self
            .packages
            .keys()
            .chain(recorded.packages.keys())
            .collect();
        if let Some(id) = ids
            .into_iter()
            .filter(|id| self.packages.contains_key(id) || !recorded.implicit.contains(id))
            .find(|id| self.packages.get(id) != recorded.packages.get(id))
        {
            return Some(RestoreDoubt::Package {
                of: of.to_path_buf(),
                id: id.as_str().to_string(),
            });
        }
        let same = |a: &Reference, b: &Reference| {
            (a.include, a.private) == (b.include, b.private) && same_file(&a.to, &b.to, observer)
        };
        let lacks = |from: &Self, one: &Reference| !from.projects.iter().any(|b| same(one, b));
        let mut now = self.projects.iter().filter(|one| lacks(recorded, one));
        let mut then = recorded.projects.iter().filter(|one| lacks(self, one));
        let to = now.next().or_else(|| then.next())?;
        Some(RestoreDoubt::Reference {
            of: of.to_path_buf(),
            to: to.to.clone(),
        })
    }
}

fn same_file(a: &Path, b: &Path, observer: &Observer) -> bool {
    a == b
        || match (
            msbuild_observed::canonicalize(observer, a),
            msbuild_observed::canonicalize(observer, b),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
}

impl Restorable {
    /// What `parsed`, an evaluation of `project` under `framework`, says, its
    /// project references being those of `projects`.
    pub(crate) fn of(
        project: &Path,
        framework: Option<&str>,
        parsed: &ParsedProject,
        projects: &Verdict<&[ResolvedItem], ReferencesUnknown<'_>>,
    ) -> Restorable {
        let references = match projects {
            Verdict::Certain(projects) => References::evaluated(parsed, projects),
            Verdict::Unknown(_) => None,
        };
        Restorable {
            project: project.to_path_buf(),
            framework: framework.map(str::to_string),
            references,
            directory: parsed.property("MSBuildProjectExtensionsPath"),
        }
    }

    /// Why the project may not be restored as it stands. `evaluate` evaluates a
    /// project for a restore ([`FOR_RESTORE`]), under a framework where it is given
    /// one.
    pub(crate) fn doubt(
        &self,
        observer: &Observer,
        evaluate: impl Fn(&Path, Option<&str>) -> Option<Restorable>,
    ) -> Option<RestoreDoubt> {
        self.check(observer, evaluate).err()
    }

    fn check(
        &self,
        observer: &Observer,
        evaluate: impl Fn(&Path, Option<&str>) -> Option<Restorable>,
    ) -> Result<(), RestoreDoubt> {
        let of = || self.project.clone();
        // Where no restore wrote anything, no evaluation has a package's files.
        let Some(written) = self.written(observer)? else {
            return Ok(());
        };
        let now = evaluate(&self.project, None);
        let now = now.ok_or_else(|| RestoreDoubt::Unknown { of: of() })?;
        if now.framework != self.framework {
            return Err(RestoreDoubt::Framework { of: of() });
        }
        let record = now.record(written, observer)?;
        let unreadable = || RestoreDoubt::Unreadable {
            of: of(),
            file: record.file.clone(),
        };
        let assets = &record.assets;
        let mut frameworks = assets.project.frameworks.values();
        let (Some(framework), None) = (frameworks.next(), frameworks.next()) else {
            return Err(RestoreDoubt::Framework { of: of() });
        };
        now.matches(&record, framework, observer)?;
        // One of each runtime the project names has the same dependencies.
        let mut targets = assets.targets.iter();
        let (_, target) = targets
            .find(|(name, _)| !name.contains('/'))
            .ok_or_else(unreadable)?;
        let libraries = assets.targets.values().flatten();
        for (name, library) in libraries.filter(|(_, library)| library.kind == "package") {
            let place = assets.libraries.get(name);
            let place = place.and_then(|place| place.path.as_ref());
            for file in library.build.keys().filter(|file| !file.ends_with("_._")) {
                let place = place.ok_or_else(unreadable)?.join(file);
                let folders = assets.package_folders.keys();
                let mut places = folders.map(|folder| folder.join(&place));
                if !places.any(|file| msbuild_observed::is_file(observer, &file)) {
                    return Err(RestoreDoubt::PackageFile {
                        of: of(),
                        file: place,
                    });
                }
            }
        }

        let directory = self.project.parent().ok_or_else(unreadable)?;
        let project_at = |name: &str| {
            let place = assets.libraries.get(name)?;
            let path = place.msbuild_project.as_ref().or(place.path.as_ref())?;
            Some(lexically_normalize(&directory.join(path)))
        };
        let projects: BTreeMap<&str, PathBuf> = target
            .iter()
            .filter(|(_, library)| library.kind == "project")
            .map(|(name, _)| {
                let id = name.split('/').next().unwrap_or(name);
                Some((id, project_at(name)?))
            })
            .collect::<Option<_>>()
            .ok_or_else(unreadable)?;
        for (name, library) in target.iter().filter(|(_, l)| l.kind == "project") {
            let path = project_at(name).ok_or_else(unreadable)?;
            let unknown = || RestoreDoubt::Unknown { of: path.clone() };
            let taken_for = library.framework.as_deref().ok_or_else(unreadable)?;
            let taken_for = NuGetFramework::parse(taken_for).map_err(|_| unreadable())?;
            let mut other = evaluate(&path, None).ok_or_else(unknown)?;
            let written = other.written(observer)?;
            let written = written.ok_or_else(|| RestoreDoubt::Missing {
                of: path.clone(),
                file: path.clone(),
            })?;
            let its = other.record(written, observer)?;
            let frameworks = &its.assets.project.frameworks;
            let its_framework = frameworks
                .iter()
                .find(|(name, given)| {
                    let name = given.framework.as_ref().unwrap_or(name);
                    NuGetFramework::parse(name).is_ok_and(|framework| framework == taken_for)
                })
                .map(|(_, given)| given)
                .ok_or_else(|| RestoreDoubt::Framework { of: path.clone() })?;
            if frameworks.len() > 1 {
                other = evaluate(&path, Some(&its_framework.target_alias)).ok_or_else(unknown)?;
            }
            let passed_on = other.matches(&its, its_framework, observer)?;
            passed_on.are_those(library, framework, &projects, &path, observer)?;
        }
        Ok(())
    }

    /// The files of the last restore of the project: `None` where there was none, and
    /// it needs none, or where a build would not import them.
    fn written(&self, observer: &Observer) -> Result<Option<Written>, RestoreDoubt> {
        let of = || self.project.clone();
        let needed = self.references.as_ref().map(References::need_restore);
        let unknown = || RestoreDoubt::Unknown { of: of() };
        let directory = match &self.directory {
            PropertyRead::Value(directory) => PathBuf::from(directory),
            // Nothing the evaluation met says where, as an SDK does before it imports
            // NuGet's files. So it imports none, whatever a restore wrote.
            PropertyRead::Unset | PropertyRead::UnsetInexact(InexactUnset::Toolset) => {
                return Ok(None);
            }
            _ => return Err(unknown()),
        };
        let name = self.project.file_name().ok_or_else(unknown)?;
        let generated = |suffix: &str| {
            let mut name = name.to_os_string();
            name.push(suffix);
            directory.join(name)
        };
        let assets = directory.join("project.assets.json");
        let cache = directory.join("project.nuget.cache");
        let written = [
            assets.clone(),
            cache.clone(),
            generated(".nuget.g.props"),
            generated(".nuget.g.targets"),
        ];
        let mut missing = written
            .iter()
            .filter(|file| !msbuild_observed::is_file(observer, file));
        if let Some(first) = missing.next() {
            let none = missing.count() + 1 == written.len();
            return match needed {
                Some(false) if none => Ok(None),
                None if none => Err(unknown()),
                _ => Err(RestoreDoubt::Missing {
                    of: of(),
                    file: first.clone(),
                }),
            };
        }
        Ok(Some(Written { assets, cache }))
    }

    /// What the restore that wrote these files recorded.
    fn record(&self, written: Written, observer: &Observer) -> Result<Record, RestoreDoubt> {
        let of = || self.project.clone();
        let read = |file: &Path| {
            let text = msbuild_observed::read_to_string(observer, file);
            text.map_err(|_| RestoreDoubt::Unreadable {
                of: of(),
                file: file.to_path_buf(),
            })
        };
        let cache: Cache =
            serde_json::from_str(&read(&written.cache)?).map_err(|_| RestoreDoubt::Unreadable {
                of: of(),
                file: written.cache.clone(),
            })?;
        if !cache.success {
            return Err(RestoreDoubt::Failed { of: of() });
        }
        let file = written.assets;
        let unreadable = || RestoreDoubt::Unreadable {
            of: of(),
            file: file.clone(),
        };
        let assets: Assets = serde_json::from_str(&read(&file)?).map_err(|_| unreadable())?;
        if !same_file(
            &assets.project.restore.project_path,
            &self.project,
            observer,
        ) {
            return Err(RestoreDoubt::Elsewhere { of: of() });
        }
        Ok(Record { file, assets })
    }

    /// What the project references, where that is what `record` has for `framework`,
    /// and `framework` is the one evaluated under.
    fn matches(
        &self,
        record: &Record,
        framework: &GivenFramework,
        observer: &Observer,
    ) -> Result<&References, RestoreDoubt> {
        let of = || self.project.clone();
        let alias = &framework.target_alias;
        if !(self.framework.as_ref()).is_some_and(|now| now.eq_ignore_ascii_case(alias)) {
            return Err(RestoreDoubt::Framework { of: of() });
        }
        let references = self.references.as_ref();
        let references = references.ok_or_else(|| RestoreDoubt::Unknown { of: of() })?;
        let given = &record.assets.project;
        let recorded = given
            .frameworks
            .iter()
            .find(|(_, given)| given.target_alias == *alias)
            .and_then(|(name, _)| given.restore.frameworks.get(name))
            .and_then(|projects| References::recorded(framework, projects))
            .ok_or_else(|| RestoreDoubt::Unreadable {
                of: of(),
                file: record.file.clone(),
            })?;
        match references.differ(&recorded, &self.project, observer) {
            Some(doubt) => Err(doubt),
            None => Ok(references),
        }
    }
}

impl References {
    /// Holds that `library`, which is what the restore of another project
    /// recorded of this one (`of`), passes these on: each but those it keeps to
    /// itself, and those `pruned` prunes for being the framework's own.
    /// `projects` are the projects of that restore.
    fn are_those(
        &self,
        library: &Library,
        pruned: &GivenFramework,
        projects: &BTreeMap<&str, PathBuf>,
        of: &Path,
        observer: &Observer,
    ) -> Result<(), RestoreDoubt> {
        let package = |id: &str| RestoreDoubt::Package {
            of: of.to_path_buf(),
            id: id.to_string(),
        };
        let mut taken: BTreeMap<PackageId, &String> = BTreeMap::new();
        let mut taken_projects = Vec::new();
        for (id, version) in &library.dependencies {
            match projects.get(id.as_str()) {
                Some(path) => taken_projects.push(path),
                None => {
                    let parsed = PackageId::parse(id).map_err(|_| package(id))?;
                    if !adds_nothing(&parsed) {
                        taken.insert(parsed, version);
                    }
                }
            }
        }
        let passed_on = |private: LibraryIncludeFlags| private != LibraryIncludeFlags::ALL;
        for (id, now) in &self.packages {
            let prunes = || {
                let least = VersionRange::parse(&now.range).ok();
                let least = least.as_ref().and_then(VersionRange::min_version);
                let pruned = pruned.packages_to_prune.iter();
                let mut of_it = pruned.filter(|(name, _)| name.eq_ignore_ascii_case(id.as_str()));
                least.is_some_and(|least| {
                    of_it.any(|(_, to)| VersionRange::parse(to).is_ok_and(|to| to.satisfies(least)))
                })
            };
            let same = match taken.remove(id) {
                Some(version) => {
                    passed_on(now.private)
                        && VersionRange::parse(version)
                            .is_ok_and(|range| range.to_normalized_string() == now.range)
                }
                None => !passed_on(now.private) || prunes(),
            };
            if !same {
                return Err(package(id.as_str()));
            }
        }
        if let Some(id) = taken.keys().next() {
            return Err(package(id.as_str()));
        }
        let (mut now, mut then) = (Vec::new(), taken_projects);
        for reference in self.projects.iter().filter(|one| passed_on(one.private)) {
            match then
                .iter()
                .position(|to| same_file(to, &reference.to, observer))
            {
                Some(at) => {
                    then.remove(at);
                }
                None => now.push(&reference.to),
            }
        }
        match now.into_iter().chain(then).next() {
            Some(to) => Err(RestoreDoubt::Reference {
                of: of.to_path_buf(),
                to: to.clone(),
            }),
            None => Ok(()),
        }
    }
}
