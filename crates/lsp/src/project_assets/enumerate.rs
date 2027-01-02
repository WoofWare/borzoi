//! List compile-time references from one parsed assets file without reading any files
//! from disk.

use crate::project_assets::framework::NETSTANDARD_LIBRARY;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::project_assets::RestoredPackage;
use crate::project_assets::error::ProjectAssetsError;
use crate::project_assets::raw::RawAssets;
use crate::project_assets::tfm;

/// A single symbolic reference discovered in one `project.assets.json`.
///
/// `PackageDll` carries one candidate absolute path per configured
/// `packageFolders` entry, in JSON-document order: NuGet writes the
/// primary global packages folder first, then any fallback folders.
/// The shell is expected to pick the first candidate that exists on
/// disk; only the primary location is hit in the overwhelmingly common
/// single-folder case. `ProjectRef` is the absolute path of a
/// referenced `.fsproj` / `.csproj` plus the *producer's base TFM* that
/// NuGet selected for this consumer (short form, e.g. `netstandard2.0`).
/// `Framework` carries the shared-framework name and the TFM, deferring
/// on-disk resolution to the shell layer.
///
/// **Caveat on `ProjectRef::tfm` and platform-qualified TFMs.** NuGet
/// writes the `framework` field on project-kind target entries as the
/// `.NETFramework`/`.NETCoreApp`/`.NETStandard` long moniker only —
/// without the target-platform suffix. For a `net8.0-windows` consumer
/// referencing a `net8.0-windows` producer, the field reads
/// `.NETCoreApp,Version=v8.0` and round-trips here as `net8.0`. This is
/// not a bug in normalisation: the platform suffix is genuinely not in
/// the consumer's assets file. Recovering the producer's full TFM
/// requires reading the producer's own `project.frameworks` (see Phase
/// 3 of `docs/completed/multi-tfm-resolution-plan.md`). Phase 1 consumers don't
/// dispatch on `tfm` yet, so storing the base form is correct for
/// today and the cross-reference layer can lift it later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    PackageDll {
        candidates: Vec<PathBuf>,
    },
    ProjectRef {
        project_path: PathBuf,
        tfm: String,
        /// The producer's **evaluated** output assembly simple name, from the
        /// project-kind target entry's `compile` asset
        /// (`bin/placeholder/<AssemblyName>.dll`). NuGet's restore evaluated
        /// the producer project to write it, so an `<AssemblyName>` override
        /// is already applied — this is what lets the F# output-DLL locator
        /// find a renamed output instead of assuming the project-file stem.
        /// `None` when the entry has no non-placeholder `compile` asset (a
        /// hand-edited assets file, or a producer with no compile-time
        /// output); the consumer falls back to the stem assumption.
        assembly_name: Option<String>,
    },
    Framework {
        name: String,
        tfm: String,
        /// The directory the assets file's *selected* assets put this
        /// framework's reference assemblies in, relative to a package folder
        /// (`netstandard.library/2.0.3/build/netstandard2.0/ref`) — set only
        /// for a framework whose reference assemblies ship inside an ordinary
        /// package rather than a targeting pack. Resolution uses it verbatim:
        /// both the package version and the asset TFM are NuGet's choices, and
        /// neither can be rebuilt from the consumer's TFM.
        package_ref_dir: Option<String>,
    },
}

/// Pure enumeration of one parsed `project.assets.json`.
///
/// `project_dir` is the directory of the project the assets file belongs to.
/// Project reference relative paths in `libraries[..].path` are resolved
/// against it, as NuGet writes them relative to the project file. No
/// filesystem access is performed.
pub fn enumerate_one(
    assets: &RawAssets,
    project_dir: &Path,
) -> Result<Vec<Reference>, ProjectAssetsError> {
    let (tfm, target) = single_target(assets)?;
    enumerate_target(assets, project_dir, tfm, target)
}

/// List references for `tfm` in a restore that may contain several target frameworks.
/// If the restore has no matching target, report an error.
pub fn enumerate_one_for_tfm(
    assets: &RawAssets,
    project_dir: &Path,
    tfm: &str,
) -> Result<Vec<Reference>, ProjectAssetsError> {
    let target = lookup_target_for_tfm(assets, tfm)?;
    enumerate_target(assets, project_dir, tfm, target)
}

/// Each package in the root project's chosen target (`tfm`, or else its only
/// one), by its id in lower case. A project that it references is there too, with the
/// path of its file.
pub fn packages(assets: &RawAssets, tfm: Option<&str>) -> BTreeMap<String, RestoredPackage> {
    let target = match tfm {
        Some(tfm) => lookup_target_for_tfm(assets, tfm),
        None => single_target(assets).map(|(_, target)| target),
    };
    target
        .into_iter()
        .flat_map(|target| target.keys())
        .filter_map(|name_version| {
            let (id, _) = name_version.split_once('/')?;
            let library = assets.libraries.get(name_version)?;
            let package = RestoredPackage {
                path: library.path.clone()?,
                sha512: library.sha512.clone(),
            };
            Some((id.to_ascii_lowercase(), package))
        })
        .collect()
}

/// Shared body of [`enumerate_one`] / [`enumerate_one_for_tfm`]: walk the
/// chosen target group. `tfm` is used for the `project.frameworks` lookup
/// (framework references); in the caller-chosen case a spelling that misses
/// the frameworks key just yields no framework references (under-resolve).
fn enumerate_target(
    assets: &RawAssets,
    project_dir: &Path,
    tfm: &str,
    target: &std::collections::BTreeMap<String, crate::project_assets::raw::RawTargetEntry>,
) -> Result<Vec<Reference>, ProjectAssetsError> {
    if assets.package_folders.is_empty() {
        return Err(ProjectAssetsError::PackageFolderMissing);
    }

    let mut out = Vec::new();

    for (name_version, entry) in target {
        match entry.kind.as_str() {
            "project" => {
                let library = assets.libraries.get(name_version).ok_or_else(|| {
                    ProjectAssetsError::LibraryEntryMissing {
                        name_version: name_version.clone(),
                    }
                })?;
                // Prefer `msbuildProject` over `path`: NuGet lowercases the
                // directory portion of `path` for project libraries, which
                // produces a non-existent path on case-sensitive filesystems
                // when the actual directory has mixed case.
                let rel = library
                    .msbuild_project
                    .as_deref()
                    .or(library.path.as_deref())
                    .ok_or_else(|| ProjectAssetsError::ProjectRefMissingPath {
                        name_version: name_version.clone(),
                    })?;
                // NuGet writes `framework` on every project-kind target
                // entry. Absence implies a hand-edited or pre-multi-TFM
                // assets file; refuse to guess — downstream sidecar
                // dispatch needs the producer's TFM to configure the
                // right Roslyn workspace.
                let producer_tfm = entry.framework.as_deref().ok_or_else(|| {
                    ProjectAssetsError::ProjectRefUnresolved {
                        name_version: name_version.clone(),
                    }
                })?;
                out.push(Reference::ProjectRef {
                    project_path: project_dir.join(rel),
                    tfm: tfm::short_framework_name(producer_tfm).ok_or_else(|| {
                        ProjectAssetsError::ProjectRefFrameworkUnconverted {
                            name_version: name_version.clone(),
                            framework: producer_tfm.to_string(),
                        }
                    })?,
                    assembly_name: project_assembly_name(entry),
                });
            }
            "package" => {
                let library = assets.libraries.get(name_version).ok_or_else(|| {
                    ProjectAssetsError::LibraryEntryMissing {
                        name_version: name_version.clone(),
                    }
                })?;
                let library_path = library.path.as_deref().ok_or_else(|| {
                    ProjectAssetsError::LibraryEntryMissing {
                        name_version: name_version.clone(),
                    }
                })?;
                let Some(compile) = entry.compile.as_ref() else {
                    continue;
                };
                for rel_dll in compile.keys() {
                    if is_placeholder(rel_dll) {
                        continue;
                    }
                    let candidates: Vec<PathBuf> = assets
                        .package_folders
                        .iter()
                        .map(|folder| folder.join(library_path).join(rel_dll))
                        .collect();
                    out.push(Reference::PackageDll { candidates });
                }
            }
            _ => {
                // Unknown library kind. Ignore — NuGet may add new variants
                // (e.g. "msbuild"-typed source projects in future). A real
                // assets file we couldn't read would be more useful as a
                // partial result than an error.
            }
        }
    }

    if let Some(frameworks) = assets.project.frameworks.get(tfm) {
        for name in frameworks.framework_references.keys() {
            out.push(Reference::Framework {
                name: name.clone(),
                tfm: tfm.to_string(),
                package_ref_dir: None,
            });
        }
    }

    // A **netstandard** project has no `frameworkReferences` — that is a net5+
    // concept — and the `NETStandard.Library` entry that stands in for them is a
    // *package* whose compile asset is the `_._` placeholder. Nothing in the
    // assets file therefore names the BCL, yet the project compiles against
    // one: MSBuild takes the reference assemblies from that package's own
    // `build/{tfm}/ref` directory. Emit it as the framework reference it
    // effectively is, so it goes down the same resolution path — otherwise the
    // reference set has no core library at all, and every imported name in such
    // a project is unresolvable (measured on `WoofWare.Expect`: FCS reports
    // 1008 errors from our set, starting with `RequireQualifiedAccess is not
    // defined`).
    //
    // Keyed on the target entry, never on the TFM: a project built with
    // `DisableImplicitFrameworkReferences` has no such entry, and inventing one
    // would let us resolve names the compiler rejects. The *selected* package
    // directory rides along for the same reason — the restore chose a version.
    // `NETStandard.Library.targets` adds its reference directory only when the
    // consumer's `TargetFrameworkIdentifier` is `.NETStandard`, so a `net8.0`
    // project that merely references the package compiles against
    // `Microsoft.NETCore.App` alone — adding the old facade set beside it would
    // be a reference set the compiler does not have.
    if tfm.starts_with("netstandard")
        && !out
            .iter()
            .any(|r| matches!(r, Reference::Framework { name, .. } if name == NETSTANDARD_LIBRARY))
        && let Some(package_ref_dir) = netstandard_library_ref_dir(assets, target)
    {
        out.push(Reference::Framework {
            name: NETSTANDARD_LIBRARY.to_string(),
            tfm: tfm.to_string(),
            package_ref_dir: Some(package_ref_dir),
        });
    }

    Ok(out)
}

/// Where the assets file's selected assets put `NETStandard.Library`'s
/// reference assemblies, relative to a package folder — `None` when the target
/// does not contain it as a *package* (`DisableImplicitFrameworkReferences`, a
/// TFM with real framework references, or a project reference that merely
/// shares the name), or when NuGet selected no `build` asset to sit beside.
///
/// Both halves come from the file: the package directory is the version the
/// restore chose, and the `build/{tfm}` directory is the asset NuGet's content
/// model selected — which is *not* the consumer's TFM in general (a
/// netstandard2.1 project referencing 2.0.3 gets the 2.0 asset, and compiles
/// against the 2.0 references beside it).
fn netstandard_library_ref_dir(
    assets: &RawAssets,
    target: &std::collections::BTreeMap<String, crate::project_assets::raw::RawTargetEntry>,
) -> Option<String> {
    let (name_version, entry) = target.iter().find(|(name_version, entry)| {
        entry.kind == "package"
            && name_version
                .split_once('/')
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case(NETSTANDARD_LIBRARY))
    })?;
    let library = assets.libraries.get(name_version)?;
    if library.kind != "package" {
        return None;
    }
    let package_path = library.path.as_deref()?;
    // The selected `build` asset names the directory MSBuild imported from; the
    // reference assemblies are its `ref` sibling. A `_._` placeholder selects
    // nothing, so there is nothing beside it.
    let build_dir = entry
        .build
        .as_ref()?
        .keys()
        .filter(|asset| !asset.ends_with("/_._"))
        .filter_map(|asset| asset.rsplit_once('/').map(|(dir, _)| dir))
        .next()?;
    Some(format!("{package_path}/{build_dir}/ref"))
}

/// Pick the single compile-time TFM and the matching target group.
///
/// The TFM is sourced from `project.frameworks`, not `targets`: when a
/// project is restored with a `RuntimeIdentifier`, NuGet writes both a
/// bare-TFM target (e.g. `net8.0`) and one or more RID-qualified
/// targets (e.g. `net8.0/osx-arm64`), but `project.frameworks` only
/// lists the bare TFM. Gating on `targets.len()` would spuriously
/// reject those projects as multi-targeted.
///
/// The target is found by [`lookup_target_for_tfm`], which matches a
/// long-moniker key (`.NETStandard,Version=v2.0` for `netstandard2.0`) by
/// its short form as NuGet converts it.
fn single_target(
    assets: &RawAssets,
) -> Result<
    (
        &String,
        &std::collections::BTreeMap<String, crate::project_assets::raw::RawTargetEntry>,
    ),
    ProjectAssetsError,
> {
    if assets.project.frameworks.len() != 1 {
        return Err(ProjectAssetsError::MultipleOrNoTargets {
            found: assets.project.frameworks.keys().cloned().collect(),
        });
    }
    let (tfm, _) = assets.project.frameworks.iter().next().expect("len == 1");
    let target = lookup_target_for_tfm(assets, tfm)?;
    Ok((tfm, target))
}

/// Find the `targets[<tfm>]` entry for a specified TFM, with the
/// netstandard-alias fallback.
///
/// Direct match wins. When absent, normalise each (non-RID-qualified)
/// target key via `tfm::short_framework_name` and require *exact*
/// equality with the requested `tfm`; a key that does not convert matches
/// nothing. That handles the `project.frameworks` short alias against the
/// `targets` long moniker (e.g. `netstandard2.0` ↔
/// `.NETStandard,Version=v2.0`) while still erroring when no target
/// genuinely matches the request: a stale single-TFM restore (assets has
/// `net8.0`, the LSP picks `net9.0`) is `TargetForTfmMissing`, never the
/// wrong graph.
pub(super) fn lookup_target_for_tfm<'a>(
    assets: &'a RawAssets,
    tfm: &str,
) -> Result<
    &'a std::collections::BTreeMap<String, crate::project_assets::raw::RawTargetEntry>,
    ProjectAssetsError,
> {
    if let Some(target) = assets.targets.get(tfm) {
        return Ok(target);
    }
    let matches: Vec<&std::collections::BTreeMap<String, _>> = assets
        .targets
        .iter()
        .filter(|(k, _)| !k.contains('/') && tfm::short_framework_name(k).as_deref() == Some(tfm))
        .map(|(_, v)| v)
        .collect();
    if let [single] = matches.as_slice() {
        return Ok(single);
    }
    Err(ProjectAssetsError::TargetForTfmMissing {
        tfm: tfm.to_string(),
        found: assets.targets.keys().cloned().collect(),
    })
}

fn is_placeholder(rel: &str) -> bool {
    Path::new(rel).file_name().is_some_and(|n| n == "_._")
}

/// The producer's output assembly simple name recorded on a project-kind
/// target entry: the file stem of its `compile` asset
/// (`bin/placeholder/<AssemblyName>.dll`). A project produces one primary
/// output, so a well-formed entry has exactly one non-placeholder compile
/// asset; anything else (none, or several distinct stems) yields `None` —
/// refuse to guess rather than pick one (D5: under-resolve, never wrong).
fn project_assembly_name(entry: &crate::project_assets::raw::RawTargetEntry) -> Option<String> {
    let compile = entry.compile.as_ref()?;
    let mut stems = compile
        .keys()
        .filter(|rel| !is_placeholder(rel))
        .filter_map(|rel| Path::new(rel).file_stem())
        .filter_map(|stem| stem.to_str());
    let first = stems.next()?;
    if stems.any(|other| other != first) {
        return None;
    }
    Some(first.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_assets::raw::{
        RawAssets, RawLibrary, RawProject, RawProjectFramework, RawTargetEntry,
    };
    use proptest::prelude::*;
    use std::collections::BTreeMap;

    fn load_fixture(name: &str) -> RawAssets {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/project_assets")
            .join(name);
        let text = crate::observed::host_fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
    }

    #[test]
    fn fixture_enumerates_expected_compile_dlls() {
        let assets = load_fixture("single_tfm.json");
        let refs = enumerate_one(&assets, Path::new("/tmp/dummy")).unwrap();

        // The fixture has a single packageFolder, so each PackageDll's
        // `candidates` is a one-element vec — pull the sole candidate.
        let package_dlls: Vec<&Path> = refs
            .iter()
            .filter_map(|r| match r {
                Reference::PackageDll { candidates } => {
                    assert_eq!(candidates.len(), 1, "single-folder fixture");
                    Some(candidates[0].as_path())
                }
                _ => None,
            })
            .collect();

        // FCS, FSharp.Core, FSharp.SystemTextJson — compile assets we know
        // are present from the deserialisation test.
        assert!(
            package_dlls.iter().any(|p| p.ends_with(
                "fsharp.compiler.service/43.12.204/lib/netstandard2.0/FSharp.Compiler.Service.dll"
            )),
            "missing FSharp.Compiler.Service.dll, got {package_dlls:?}"
        );
        assert!(
            package_dlls
                .iter()
                .any(|p| p.file_name().is_some_and(|n| n == "FSharp.Core.dll")
                    && p.to_string_lossy().contains("fsharp.core/10.1.204")),
            "missing FSharp.Core.dll, got {package_dlls:?}"
        );

        // All paths must be rooted at the package folder.
        for p in &package_dlls {
            assert!(
                p.starts_with("/Users/patrick/.nuget/packages/"),
                "not under packages folder: {}",
                p.display()
            );
        }

        // No `_._` leaks.
        for p in &package_dlls {
            assert!(
                p.file_name().is_none_or(|n| n != "_._"),
                "_._ leaked: {}",
                p.display()
            );
        }

        // Exactly one Framework reference (Microsoft.NETCore.App).
        let frameworks: Vec<&str> = refs
            .iter()
            .filter_map(|r| match r {
                Reference::Framework { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(frameworks, vec!["Microsoft.NETCore.App"]);
    }

    fn build_assets(targets: BTreeMap<String, BTreeMap<String, RawTargetEntry>>) -> RawAssets {
        let package_folders = vec![PathBuf::from("/pkgs/")];
        let mut frameworks = BTreeMap::new();
        for tfm in targets.keys() {
            // Skip RID-qualified target keys so the project.frameworks
            // map only ever contains bare TFMs, as real assets files do.
            if tfm.contains('/') {
                continue;
            }
            frameworks.insert(
                tfm.clone(),
                RawProjectFramework {
                    framework_references: BTreeMap::new(),
                },
            );
        }
        RawAssets {
            version: 3,
            targets,
            libraries: BTreeMap::new(),
            package_folders,
            project: RawProject { frameworks },
        }
    }

    /// Another framework can be restored with another version, in another folder.
    #[test]
    fn a_packages_path_is_the_one_of_the_chosen_framework() {
        let text = r#"{
            "version": 3,
            "targets": {
                "net10.0": { "Some.Package/2.0.0": { "type": "package" } },
                "net9.0": { "Some.Package/1.0.0": { "type": "package" } }
            },
            "libraries": {
                "Some.Package/1.0.0": { "type": "package", "path": "some.package/1.0.0", "sha512": "1.0.0" },
                "Some.Package/2.0.0": { "type": "package", "path": "some.package/2.0.0", "sha512": "2.0.0" }
            },
            "packageFolders": {},
            "project": { "frameworks": {} }
        }"#;
        let assets: RawAssets = serde_json::from_str(text).expect("an assets file");
        for (tfm, version) in [("net10.0", "2.0.0"), ("net9.0", "1.0.0")] {
            let package = RestoredPackage {
                path: format!("some.package/{version}"),
                sha512: Some(version.to_owned()),
            };
            let expected = [("some.package".to_owned(), package)];
            assert_eq!(packages(&assets, Some(tfm)), expected.into());
        }
        assert_eq!(packages(&assets, None), BTreeMap::new());
    }

    /// A netstandard target's `NETStandard.Library` entry stands in for the
    /// framework references the TFM does not have, so it becomes one — carrying
    /// the package directory the restore *selected*.
    #[test]
    fn a_netstandard_target_names_its_library_as_a_framework() {
        let mut entries = BTreeMap::new();
        entries.insert(
            "NETStandard.Library/2.0.3".to_string(),
            RawTargetEntry {
                kind: "package".to_string(),
                compile: None,
                framework: None,
                // NuGet's content model selected the 2.0 build asset; the
                // reference assemblies sit beside it.
                build: Some(BTreeMap::from([(
                    "build/netstandard2.0/NETStandard.Library.targets".to_string(),
                    serde_json::Value::Object(serde_json::Map::new()),
                )])),
            },
        );
        let mut targets = BTreeMap::new();
        targets.insert("netstandard2.0".to_string(), entries);
        let mut assets = build_assets(targets);
        assets.libraries.insert(
            "NETStandard.Library/2.0.3".to_string(),
            RawLibrary {
                sha512: None,
                kind: "package".to_string(),
                path: Some("netstandard.library/2.0.3".to_string()),
                msbuild_project: None,
            },
        );

        let refs = enumerate_one(&assets, Path::new("/tmp")).expect("enumerates");
        let frameworks: Vec<(&str, Option<&str>)> = refs
            .iter()
            .filter_map(|r| match r {
                Reference::Framework {
                    name,
                    package_ref_dir,
                    ..
                } => Some((name.as_str(), package_ref_dir.as_deref())),
                _ => None,
            })
            .collect();
        assert_eq!(
            frameworks,
            vec![(
                "NETStandard.Library",
                // The *selected* build asset's directory, not the consumer's
                // TFM: NuGet's content model chose `build/netstandard2.0`.
                Some("netstandard.library/2.0.3/build/netstandard2.0/ref")
            )]
        );
    }

    /// …and only for a **netstandard** consumer. `NETStandard.Library.targets`
    /// adds its references only when `TargetFrameworkIdentifier` is
    /// `.NETStandard`, so a `net8.0` project that merely references the package
    /// compiles against `Microsoft.NETCore.App` alone.
    #[test]
    fn a_net_target_referencing_the_library_gets_no_netstandard_bcl() {
        let mut entries = BTreeMap::new();
        entries.insert(
            "NETStandard.Library/2.0.3".to_string(),
            RawTargetEntry {
                kind: "package".to_string(),
                compile: None,
                framework: None,
                build: Some(BTreeMap::from([(
                    "build/netstandard2.0/NETStandard.Library.targets".to_string(),
                    serde_json::Value::Object(serde_json::Map::new()),
                )])),
            },
        );
        let mut targets = BTreeMap::new();
        targets.insert("net8.0".to_string(), entries);
        let mut assets = build_assets(targets);
        assets.libraries.insert(
            "NETStandard.Library/2.0.3".to_string(),
            RawLibrary {
                sha512: None,
                kind: "package".to_string(),
                path: Some("netstandard.library/2.0.3".to_string()),
                msbuild_project: None,
            },
        );

        let refs = enumerate_one(&assets, Path::new("/tmp")).expect("enumerates");
        assert!(
            !refs
                .iter()
                .any(|r| matches!(r, Reference::Framework { .. })),
            "a net8.0 consumer gets no netstandard facade set: {refs:?}"
        );
    }

    /// …and *only* when the target has it. `DisableImplicitFrameworkReferences`
    /// leaves a netstandard target with no such entry, and MSBuild then compiles
    /// against no BCL; inventing one from any cached copy would let us resolve
    /// names the compiler rejects.
    #[test]
    fn a_netstandard_target_without_the_library_gets_no_framework() {
        let mut targets = BTreeMap::new();
        targets.insert("netstandard2.0".to_string(), BTreeMap::new());
        let assets = build_assets(targets);

        let refs = enumerate_one(&assets, Path::new("/tmp")).expect("enumerates");
        assert!(
            !refs
                .iter()
                .any(|r| matches!(r, Reference::Framework { .. })),
            "no framework reference is in the assets file: {refs:?}"
        );
    }

    #[test]
    fn multiple_tfms_errors() {
        let mut targets = BTreeMap::new();
        targets.insert("net6.0".to_string(), BTreeMap::new());
        targets.insert("net8.0".to_string(), BTreeMap::new());
        let assets = build_assets(targets);

        match enumerate_one(&assets, Path::new("/tmp")) {
            Err(ProjectAssetsError::MultipleOrNoTargets { found }) => {
                assert_eq!(found, vec!["net6.0".to_string(), "net8.0".to_string()]);
            }
            other => panic!("expected MultipleOrNoTargets, got {other:?}"),
        }
    }

    #[test]
    fn no_tfms_errors() {
        let assets = build_assets(BTreeMap::new());
        match enumerate_one(&assets, Path::new("/tmp")) {
            Err(ProjectAssetsError::MultipleOrNoTargets { found }) => {
                assert!(found.is_empty());
            }
            other => panic!("expected MultipleOrNoTargets, got {other:?}"),
        }
    }

    #[test]
    fn rid_qualified_target_does_not_count_as_extra_tfm() {
        // When restored with a RuntimeIdentifier, NuGet writes both
        // `net8.0` and `net8.0/osx-arm64` as targets but only `net8.0`
        // in project.frameworks. The gate should pass and the bare
        // TFM's target should be used.
        let mut pkg_compile = BTreeMap::new();
        pkg_compile.insert(
            "lib/net8.0/Bare.dll".to_string(),
            serde_json::Value::Object(Default::default()),
        );
        let mut bare_target = BTreeMap::new();
        bare_target.insert(
            "Bare/1.0.0".to_string(),
            RawTargetEntry {
                kind: "package".to_string(),
                compile: Some(pkg_compile),
                framework: None,
                build: None,
            },
        );

        let mut rid_compile = BTreeMap::new();
        rid_compile.insert(
            "lib/net8.0/Rid.dll".to_string(),
            serde_json::Value::Object(Default::default()),
        );
        let mut rid_target = BTreeMap::new();
        rid_target.insert(
            "Bare/1.0.0".to_string(),
            RawTargetEntry {
                kind: "package".to_string(),
                compile: Some(rid_compile),
                framework: None,
                build: None,
            },
        );

        let mut targets = BTreeMap::new();
        targets.insert("net8.0".to_string(), bare_target);
        targets.insert("net8.0/osx-arm64".to_string(), rid_target);
        let mut assets = build_assets(targets);
        assets.libraries.insert(
            "Bare/1.0.0".to_string(),
            RawLibrary {
                sha512: None,
                kind: "package".to_string(),
                path: Some("bare/1.0.0".to_string()),
                msbuild_project: None,
            },
        );

        let refs = enumerate_one(&assets, Path::new("/tmp")).expect("RID target must not error");
        let dlls: Vec<&Path> = refs
            .iter()
            .filter_map(|r| match r {
                Reference::PackageDll { candidates } => Some(candidates[0].as_path()),
                _ => None,
            })
            .collect();
        // Only the bare TFM's target was consulted; the RID-qualified one
        // would have produced Rid.dll instead.
        assert_eq!(
            dlls,
            vec![Path::new("/pkgs/bare/1.0.0/lib/net8.0/Bare.dll")]
        );
    }

    #[test]
    fn netstandard_alias_tfm_falls_back_to_sole_target() {
        // F# netstandard libraries hit this every time: project.frameworks
        // lists the short alias `netstandard2.0`, but `targets` has only the
        // long moniker `.NETStandard,Version=v2.0`. With no fallback, every
        // netstandard library would fail to enumerate. Verify the sole bare
        // target is picked up.
        let mut pkg_compile = BTreeMap::new();
        pkg_compile.insert(
            "lib/netstandard2.0/Foo.dll".to_string(),
            serde_json::Value::Object(Default::default()),
        );
        let mut target = BTreeMap::new();
        target.insert(
            "Foo/1.0.0".to_string(),
            RawTargetEntry {
                kind: "package".to_string(),
                compile: Some(pkg_compile),
                framework: None,
                build: None,
            },
        );

        let mut targets = BTreeMap::new();
        targets.insert(".NETStandard,Version=v2.0".to_string(), target);
        let mut assets = build_assets(targets);
        // build_assets won't have populated frameworks with our long-moniker
        // key (it skipped `,`-containing keys via its no-`/` check, but
        // `.NETStandard,Version=v2.0` has no `/`, so build_assets includes
        // it). Replace frameworks with the short alias instead.
        let mut frameworks = BTreeMap::new();
        frameworks.insert(
            "netstandard2.0".to_string(),
            RawProjectFramework {
                framework_references: BTreeMap::new(),
            },
        );
        assets.project = RawProject { frameworks };
        assets.libraries.insert(
            "Foo/1.0.0".to_string(),
            RawLibrary {
                sha512: None,
                kind: "package".to_string(),
                path: Some("foo/1.0.0".to_string()),
                msbuild_project: None,
            },
        );

        let refs = enumerate_one(&assets, Path::new("/tmp")).expect("alias fallback must succeed");
        let dlls: Vec<&Path> = refs
            .iter()
            .filter_map(|r| match r {
                Reference::PackageDll { candidates } => Some(candidates[0].as_path()),
                _ => None,
            })
            .collect();
        assert_eq!(
            dlls,
            vec![Path::new("/pkgs/foo/1.0.0/lib/netstandard2.0/Foo.dll")]
        );
    }

    #[test]
    fn target_missing_and_no_unique_bare_target_errors() {
        // Two non-matching bare targets and no key match: ambiguous, error.
        let mut targets = BTreeMap::new();
        targets.insert("net6.0".to_string(), BTreeMap::new());
        targets.insert("net7.0".to_string(), BTreeMap::new());
        let mut assets = build_assets(targets);
        // Force the project framework to be a single TFM that doesn't
        // match any target key; build_assets would otherwise produce
        // two frameworks.
        let mut frameworks = BTreeMap::new();
        frameworks.insert(
            "net8.0".to_string(),
            RawProjectFramework {
                framework_references: BTreeMap::new(),
            },
        );
        assets.project = RawProject { frameworks };

        match enumerate_one(&assets, Path::new("/tmp")) {
            Err(ProjectAssetsError::TargetForTfmMissing { tfm, found }) => {
                assert_eq!(tfm, "net8.0");
                assert_eq!(found, vec!["net6.0".to_string(), "net7.0".to_string()]);
            }
            other => panic!("expected TargetForTfmMissing, got {other:?}"),
        }
    }

    #[test]
    fn package_folders_preserve_document_order_through_serde() {
        // Two packageFolders in non-lexicographic JSON order. After
        // deserialising and using `enumerate_one`, the first key (per
        // JSON order) must be the one used to root package DLLs, not
        // the lexicographically smallest. Use raw JSON text rather
        // than the `json!` macro: `serde_json::Value::Object` sorts
        // its keys (unless the `preserve_order` feature is on), so
        // round-tripping through Value would lose the property we
        // want to assert. Direct `from_str` parses character-by-
        // character and preserves order via MapAccess.
        let json = r#"{
            "version": 3,
            "targets": {
                "net8.0": {
                    "Foo/1.0.0": {
                        "type": "package",
                        "compile": { "lib/net8.0/Foo.dll": {} }
                    }
                }
            },
            "libraries": {
                "Foo/1.0.0": { "type": "package", "path": "foo/1.0.0" }
            },
            "packageFolders": {
                "/zzz-primary/": {},
                "/aaa-fallback/": {}
            },
            "project": { "frameworks": { "net8.0": {} } }
        }"#;
        let assets: RawAssets = serde_json::from_str(json).unwrap();
        assert_eq!(
            assets.package_folders,
            vec![
                PathBuf::from("/zzz-primary/"),
                PathBuf::from("/aaa-fallback/")
            ]
        );

        let refs = enumerate_one(&assets, Path::new("/tmp")).unwrap();
        // Each PackageDll has one candidate per packageFolder, in
        // the same JSON order: primary first, fallback second. The
        // shell layer picks the first existing one (or falls back
        // to the primary), but at the enumerate layer we just expose
        // the candidates.
        let candidates: Vec<&[PathBuf]> = refs
            .iter()
            .filter_map(|r| match r {
                Reference::PackageDll { candidates } => Some(candidates.as_slice()),
                _ => None,
            })
            .collect();
        assert_eq!(candidates.len(), 1, "one Foo.dll expected");
        assert_eq!(
            candidates[0],
            &[
                PathBuf::from("/zzz-primary/foo/1.0.0/lib/net8.0/Foo.dll"),
                PathBuf::from("/aaa-fallback/foo/1.0.0/lib/net8.0/Foo.dll"),
            ]
        );
    }

    #[test]
    fn project_ref_resolves_relative_to_project_dir() {
        let mut target = BTreeMap::new();
        target.insert(
            "Other/1.0.0".to_string(),
            RawTargetEntry {
                kind: "project".to_string(),
                compile: None,
                framework: Some("net8.0".to_string()),
                build: None,
            },
        );
        let mut targets = BTreeMap::new();
        targets.insert("net8.0".to_string(), target);
        let mut assets = build_assets(targets);
        assets.libraries.insert(
            "Other/1.0.0".to_string(),
            RawLibrary {
                sha512: None,
                kind: "project".to_string(),
                path: Some("../Other/Other.fsproj".to_string()),
                msbuild_project: None,
            },
        );

        // Project dir is one level above the assets file dir.
        let refs = enumerate_one(&assets, Path::new("/repo/MyProj")).unwrap();
        assert_eq!(
            refs,
            vec![Reference::ProjectRef {
                project_path: PathBuf::from("/repo/MyProj/../Other/Other.fsproj"),
                tfm: "net8.0".to_string(),
                assembly_name: None,
            }]
        );
    }

    #[test]
    fn project_ref_prefers_msbuild_project_over_path() {
        // NuGet lowercases the directory in `path` for project libraries
        // but preserves the on-disk case in `msbuildProject`. The
        // resolver must follow `msbuildProject` so the resulting path
        // is correct on case-sensitive filesystems.
        let mut target = BTreeMap::new();
        target.insert(
            "Other/1.0.0".to_string(),
            RawTargetEntry {
                kind: "project".to_string(),
                compile: None,
                framework: Some("net8.0".to_string()),
                build: None,
            },
        );
        let mut targets = BTreeMap::new();
        targets.insert("net8.0".to_string(), target);
        let mut assets = build_assets(targets);
        assets.libraries.insert(
            "Other/1.0.0".to_string(),
            RawLibrary {
                sha512: None,
                kind: "project".to_string(),
                path: Some("../mixedcase/Other.fsproj".to_string()),
                msbuild_project: Some("../MixedCase/Other.fsproj".to_string()),
            },
        );

        let refs = enumerate_one(&assets, Path::new("/repo/MyProj")).unwrap();
        assert_eq!(
            refs,
            vec![Reference::ProjectRef {
                project_path: PathBuf::from("/repo/MyProj/../MixedCase/Other.fsproj"),
                tfm: "net8.0".to_string(),
                assembly_name: None,
            }]
        );
    }

    #[test]
    fn project_ref_extracts_evaluated_assembly_name_from_compile_asset() {
        // NuGet records the producer's *evaluated* output name as the
        // project-kind entry's compile asset (`bin/placeholder/<name>.dll`),
        // so an `<AssemblyName>` override surfaces here — the name need not
        // match the project-file stem.
        let mut compile = BTreeMap::new();
        compile.insert(
            "bin/placeholder/RenamedOutput.dll".to_string(),
            serde_json::Value::Object(Default::default()),
        );
        let mut target = BTreeMap::new();
        target.insert(
            "Other/1.0.0".to_string(),
            RawTargetEntry {
                kind: "project".to_string(),
                compile: Some(compile),
                framework: Some("net8.0".to_string()),
                build: None,
            },
        );
        let mut targets = BTreeMap::new();
        targets.insert("net8.0".to_string(), target);
        let mut assets = build_assets(targets);
        assets.libraries.insert(
            "Other/1.0.0".to_string(),
            RawLibrary {
                sha512: None,
                kind: "project".to_string(),
                path: Some("../Other/Other.fsproj".to_string()),
                msbuild_project: None,
            },
        );

        let refs = enumerate_one(&assets, Path::new("/repo/MyProj")).unwrap();
        assert_eq!(
            refs,
            vec![Reference::ProjectRef {
                project_path: PathBuf::from("/repo/MyProj/../Other/Other.fsproj"),
                tfm: "net8.0".to_string(),
                assembly_name: Some("RenamedOutput".to_string()),
            }]
        );
    }

    #[test]
    fn project_assembly_name_refuses_placeholder_and_ambiguity() {
        let entry = |keys: &[&str]| RawTargetEntry {
            kind: "project".to_string(),
            compile: Some(
                keys.iter()
                    .map(|k| (k.to_string(), serde_json::Value::Object(Default::default())))
                    .collect::<BTreeMap<_, _>>(),
            ),
            framework: Some("net8.0".to_string()),
            build: None,
        };
        // A `_._` placeholder is not an output name.
        assert_eq!(
            project_assembly_name(&entry(&["bin/placeholder/_._"])),
            None
        );
        // Two distinct stems: refuse to guess.
        assert_eq!(
            project_assembly_name(&entry(&["bin/placeholder/A.dll", "bin/placeholder/B.dll"])),
            None
        );
        // The same stem twice (e.g. two asset paths for one output) is fine.
        assert_eq!(
            project_assembly_name(&entry(&["bin/one/A.dll", "bin/two/A.dll"])),
            Some("A".to_string())
        );
        // No compile section at all.
        assert_eq!(
            project_assembly_name(&RawTargetEntry {
                kind: "project".to_string(),
                compile: None,
                framework: Some("net8.0".to_string()),
                build: None,
            }),
            None
        );
    }

    /// A target key is matched to the requested framework only through
    /// NuGet's own conversion, and `v4x5` does not parse as a version, so
    /// `.NETFramework,Version=v4x5` is no `net45` target (inferred from
    /// `borzoi_nuget`'s parser, which `framework_diff` grades).
    #[test]
    fn a_target_key_nuget_cannot_parse_matches_no_framework() {
        let mut targets = BTreeMap::new();
        targets.insert(".NETFramework,Version=v4x5".to_string(), BTreeMap::new());
        let mut assets = build_assets(targets);
        assets.project.frameworks = BTreeMap::from([(
            "net45".to_string(),
            RawProjectFramework {
                framework_references: BTreeMap::new(),
            },
        )]);
        match enumerate_one(&assets, Path::new("/repo/MyProj")) {
            Err(ProjectAssetsError::TargetForTfmMissing { tfm, .. }) => assert_eq!(tfm, "net45"),
            other => panic!("expected TargetForTfmMissing, got {other:?}"),
        }
    }

    /// A producer's framework converts as NuGet converts it: a part over 9
    /// keeps the dots (`.NETFramework,Version=v4.10.2` is `net4.10.2`, run
    /// on real NuGet in #1717), and one NuGet cannot convert, or one with a
    /// profile, is an error naming it rather than a guess.
    #[test]
    fn a_producer_framework_converts_as_nuget_converts_it() {
        let assets_with = |framework: &str| {
            let mut target = BTreeMap::new();
            target.insert(
                "Other/1.0.0".to_string(),
                RawTargetEntry {
                    kind: "project".to_string(),
                    compile: None,
                    framework: Some(framework.to_string()),
                    build: None,
                },
            );
            let mut assets = build_assets(BTreeMap::from([("net48".to_string(), target)]));
            assets.libraries.insert(
                "Other/1.0.0".to_string(),
                RawLibrary {
                    sha512: None,
                    kind: "project".to_string(),
                    path: Some("../Other/Other.fsproj".to_string()),
                    msbuild_project: None,
                },
            );
            assets
        };
        let refs = enumerate_one(
            &assets_with(".NETFramework,Version=v4.10.2"),
            Path::new("/repo/MyProj"),
        )
        .unwrap();
        match refs.as_slice() {
            [Reference::ProjectRef { tfm, .. }] => assert_eq!(tfm, "net4.10.2"),
            other => panic!("{other:?}"),
        }
        for framework in [
            ".NETFramework,Version=v4x5",
            ".NETFramework,Version=v4.0,Profile=Client",
        ] {
            match enumerate_one(&assets_with(framework), Path::new("/repo/MyProj")) {
                Err(ProjectAssetsError::ProjectRefFrameworkUnconverted {
                    name_version,
                    framework: recorded,
                }) => {
                    assert_eq!(name_version, "Other/1.0.0");
                    assert_eq!(recorded, framework);
                }
                other => {
                    panic!("{framework}: expected ProjectRefFrameworkUnconverted, got {other:?}")
                }
            }
        }
    }

    #[test]
    fn project_ref_missing_framework_field_errors() {
        // The framework field is mandatory on project-kind target entries
        // because the multi-TFM sidecar path can't pick the producer's
        // workspace without it. Absence must be an error, not a silent
        // fallback to the consumer's TFM (which would give wrong results
        // exactly in the multi-TFM scenario we care about).
        let mut target = BTreeMap::new();
        target.insert(
            "Other/1.0.0".to_string(),
            RawTargetEntry {
                kind: "project".to_string(),
                compile: None,
                framework: None,
                build: None,
            },
        );
        let mut targets = BTreeMap::new();
        targets.insert("net8.0".to_string(), target);
        let mut assets = build_assets(targets);
        assets.libraries.insert(
            "Other/1.0.0".to_string(),
            RawLibrary {
                sha512: None,
                kind: "project".to_string(),
                path: Some("../Other/Other.fsproj".to_string()),
                msbuild_project: None,
            },
        );

        match enumerate_one(&assets, Path::new("/repo/MyProj")) {
            Err(ProjectAssetsError::ProjectRefUnresolved { name_version }) => {
                assert_eq!(name_version, "Other/1.0.0");
            }
            other => panic!("expected ProjectRefUnresolved, got {other:?}"),
        }
    }

    #[test]
    fn platform_qualified_consumer_records_base_producer_tfm() {
        // Empirically observed `dotnet restore` behaviour: when a
        // `net8.0-windows` consumer references a `net8.0-windows`
        // producer, NuGet writes the producer's `framework` field as
        // `.NETCoreApp,Version=v8.0` only — no `-windows` suffix. The
        // consumer's TFM key (`net8.0-windows7.0`) preserves the
        // platform, but the project library's framework field does not.
        //
        // This test pins the behaviour so phase 3 (the cross-reference
        // step that lifts the producer's full TFM by consulting its
        // own `project.frameworks`) can identify the precise locus to
        // change. Until then, `tfm` records the *base* moniker only.
        let mut target = BTreeMap::new();
        target.insert(
            "Lib/1.0.0".to_string(),
            RawTargetEntry {
                kind: "project".to_string(),
                compile: None,
                framework: Some(".NETCoreApp,Version=v8.0".to_string()),
                build: None,
            },
        );
        let mut targets = BTreeMap::new();
        targets.insert("net8.0-windows7.0".to_string(), target);
        let mut assets = build_assets(targets);
        // build_assets seeded `project.frameworks` from the targets
        // keys; that's already correct here (consumer TFM is the
        // platform-qualified one).
        assets.libraries.insert(
            "Lib/1.0.0".to_string(),
            RawLibrary {
                sha512: None,
                kind: "project".to_string(),
                path: Some("../Lib/Lib.csproj".to_string()),
                msbuild_project: Some("../Lib/Lib.csproj".to_string()),
            },
        );

        let refs = enumerate_one(&assets, Path::new("/repo/App")).unwrap();
        match refs.as_slice() {
            [Reference::ProjectRef { tfm, .. }] => {
                assert_eq!(
                    tfm, "net8.0",
                    "phase 1 records the base TFM only — recovering the platform suffix is a phase-3 cross-reference"
                );
            }
            other => panic!("expected one ProjectRef, got {other:?}"),
        }
    }

    #[test]
    fn fixture_with_long_framework_moniker_converts_to_short() {
        // multi_tfm_proj_ref.json has a project ref whose `framework`
        // is `.NETStandard,Version=v2.0`. After enumeration the
        // ProjectRef must carry the short alias.
        let assets = load_fixture("multi_tfm_proj_ref.json");
        let refs = enumerate_one(&assets, Path::new("/repo/Consumer")).unwrap();
        let project_refs: Vec<&Reference> = refs
            .iter()
            .filter(|r| matches!(r, Reference::ProjectRef { .. }))
            .collect();
        assert_eq!(project_refs.len(), 1);
        match project_refs[0] {
            Reference::ProjectRef {
                project_path,
                tfm,
                assembly_name: _,
            } => {
                assert_eq!(tfm, "netstandard2.0");
                assert!(
                    project_path.ends_with("OtherProject/OtherProject.fsproj"),
                    "msbuildProject casing must be preserved: {}",
                    project_path.display()
                );
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn placeholder_compile_entries_are_skipped() {
        let mut compile = BTreeMap::new();
        compile.insert(
            "lib/net8.0/_._".to_string(),
            serde_json::Value::Object(Default::default()),
        );
        compile.insert(
            "lib/net8.0/Real.dll".to_string(),
            serde_json::Value::Object(Default::default()),
        );
        let mut target = BTreeMap::new();
        target.insert(
            "Foo/1.0.0".to_string(),
            RawTargetEntry {
                kind: "package".to_string(),
                compile: Some(compile),
                framework: None,
                build: None,
            },
        );
        let mut targets = BTreeMap::new();
        targets.insert("net8.0".to_string(), target);
        let mut assets = build_assets(targets);
        assets.libraries.insert(
            "Foo/1.0.0".to_string(),
            RawLibrary {
                sha512: None,
                kind: "package".to_string(),
                path: Some("foo/1.0.0".to_string()),
                msbuild_project: None,
            },
        );

        let refs = enumerate_one(&assets, Path::new("/tmp")).unwrap();
        let dlls: Vec<&Path> = refs
            .iter()
            .filter_map(|r| match r {
                Reference::PackageDll { candidates } => Some(candidates[0].as_path()),
                _ => None,
            })
            .collect();
        assert_eq!(dlls, vec![Path::new("/pkgs/foo/1.0.0/lib/net8.0/Real.dll")]);
    }

    // ---- proptest generators ----

    fn arb_id() -> impl Strategy<Value = String> {
        "[A-Z][a-z]{0,5}"
    }

    fn arb_version() -> impl Strategy<Value = String> {
        (0u32..5, 0u32..10, 0u32..50).prop_map(|(a, b, c)| format!("{a}.{b}.{c}"))
    }

    const FRAMEWORKS: [(&str, &str); 3] = [
        ("net8.0", "net8.0"),
        (".NETStandard,Version=v2.0", "netstandard2.0"),
        (".NETCoreApp,Version=v3.1", "netcoreapp3.1"),
    ];

    /// Build the expected references from the generator choices, before
    /// converting those choices to the raw assets-file representation.
    fn arb_assets(tfm_count: usize) -> impl Strategy<Value = (RawAssets, Vec<Reference>)> {
        let packages =
            proptest::collection::vec((arb_id(), arb_version(), 0..4usize, any::<bool>()), 2..5);
        let projects = proptest::collection::vec((arb_id(), arb_version()), FRAMEWORKS.len());
        let frameworks = proptest::collection::vec(arb_id(), 1..4);
        (
            packages,
            projects,
            frameworks,
            0..FRAMEWORKS.len(),
            any::<bool>(),
        )
            .prop_map(move |(pkgs, projs, fws, offset, reverse)| {
                let mut package_folders =
                    vec![PathBuf::from("/primary/"), PathBuf::from("/fallback/")];
                if reverse {
                    package_folders.reverse();
                }
                let mut expected = Vec::new();
                let mut libraries = BTreeMap::new();
                let mut target = BTreeMap::new();
                for (i, (name, version, count, placeholder)) in pkgs.into_iter().enumerate() {
                    let key = format!("Pkg{i}{name}/{version}");
                    let path = key.to_lowercase();
                    let mut compile = BTreeMap::new();
                    // Include multiple assets and a placeholder in every sample.
                    for d in 0..if i == 0 { 2 } else { count } {
                        let dll = format!("lib/net8.0/A{d}.dll");
                        expected.push(Reference::PackageDll {
                            candidates: package_folders
                                .iter()
                                .map(|folder| folder.join(&path).join(&dll))
                                .collect(),
                        });
                        compile.insert(dll, serde_json::json!({}));
                    }
                    if i == 0 || placeholder {
                        compile.insert("lib/net8.0/_._".into(), serde_json::json!({}));
                    }
                    target.insert(
                        key.clone(),
                        RawTargetEntry {
                            kind: "package".into(),
                            compile: Some(compile),
                            framework: None,
                            build: None,
                        },
                    );
                    libraries.insert(
                        key,
                        RawLibrary {
                            sha512: None,
                            kind: "package".into(),
                            path: Some(path),
                            msbuild_project: None,
                        },
                    );
                }
                for (i, (name, version)) in projs.into_iter().enumerate() {
                    let (raw, short) = FRAMEWORKS[(i + offset) % FRAMEWORKS.len()];
                    let key = format!("Proj{i}{name}/{version}");
                    let path = format!("../{name}{i}/{name}{i}.fsproj");
                    expected.push(Reference::ProjectRef {
                        project_path: Path::new("/tmp").join(&path),
                        tfm: short.to_string(),
                        assembly_name: None,
                    });
                    target.insert(
                        key.clone(),
                        RawTargetEntry {
                            kind: "project".into(),
                            compile: None,
                            framework: Some(raw.into()),
                            build: None,
                        },
                    );
                    libraries.insert(
                        key,
                        RawLibrary {
                            sha512: None,
                            kind: "project".into(),
                            path: Some(path),
                            msbuild_project: None,
                        },
                    );
                }
                target.insert(
                    "Unknown/1.0.0".into(),
                    RawTargetEntry {
                        kind: "unknown".into(),
                        compile: None,
                        framework: None,
                        build: None,
                    },
                );
                let mut framework_references = BTreeMap::new();
                for (i, name) in fws.into_iter().enumerate() {
                    let name = format!("Fw{i}{name}");
                    expected.push(Reference::Framework {
                        name: name.clone(),
                        tfm: "net6.0".into(),
                        package_ref_dir: None,
                    });
                    framework_references.insert(name, serde_json::json!({}));
                }

                let mut targets = BTreeMap::new();
                let mut frameworks = BTreeMap::new();
                for i in 0..tfm_count {
                    let tfm = format!("net{}.0", 6 + i);
                    targets.insert(
                        tfm.clone(),
                        if i == 0 {
                            target.clone()
                        } else {
                            BTreeMap::new()
                        },
                    );
                    frameworks.insert(
                        tfm,
                        RawProjectFramework {
                            framework_references: if i == 0 {
                                framework_references.clone()
                            } else {
                                BTreeMap::new()
                            },
                        },
                    );
                }

                (
                    RawAssets {
                        version: 3,
                        targets,
                        libraries,
                        package_folders,
                        project: RawProject { frameworks },
                    },
                    expected,
                )
            })
    }

    // ---- properties ----

    proptest! {
        #[test]
        fn roundtrip((assets, _) in arb_assets(1)) {
            let serialised = serde_json::to_string(&assets).unwrap();
            let parsed: RawAssets = serde_json::from_str(&serialised).unwrap();
            prop_assert_eq!(parsed, assets);
        }

        #[test]
        fn tfm_gate(
            input in (0usize..4).prop_flat_map(|n| arb_assets(n).prop_map(move |a| (n, a)))
        ) {
            let (tfm_count, (assets, _)) = input;
            let result = enumerate_one(&assets, Path::new("/tmp"));
            if tfm_count == 1 {
                prop_assert!(result.is_ok(), "expected Ok for one TFM, got {:?}", result);
            } else {
                prop_assert!(
                    matches!(result, Err(ProjectAssetsError::MultipleOrNoTargets { .. })),
                    "expected MultipleOrNoTargets for {} TFMs, got {:?}",
                    tfm_count,
                    result
                );
            }
        }

        #[test]
        fn all_references_match_the_generated_assets((assets, mut expected) in arb_assets(1)) {
            let refs = enumerate_one(&assets, Path::new("/tmp")).unwrap();
            let mut counts = [0; FRAMEWORKS.len()];
            for reference in refs {
                if let Reference::ProjectRef { tfm, .. } = &reference {
                    let i = FRAMEWORKS.iter().position(|(_, short)| short == tfm).unwrap();
                    counts[i] += 1;
                }
                // Consume one occurrence. Candidate order within a package matters.
                let Some(pos) = expected.iter().position(|r| *r == reference) else {
                    return Err(TestCaseError::fail(format!("unexpected reference {reference:?}")));
                };
                expected.swap_remove(pos);
            }
            prop_assert!(expected.is_empty(), "missing references {expected:?}");
            prop_assert_eq!(counts, [1; FRAMEWORKS.len()]);
        }

        #[test]
        fn determinism((assets, _) in arb_assets(1)) {
            let a = enumerate_one(&assets, Path::new("/tmp")).unwrap();
            let b = enumerate_one(&assets, Path::new("/tmp")).unwrap();
            prop_assert_eq!(a, b);
        }
    }
}
