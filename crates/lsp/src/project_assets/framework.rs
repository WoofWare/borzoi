//! Find the reference assemblies supplied by the SDK or NuGet for a target framework.

use borzoi_msbuild::observed::{self as msbuild_observed, Observer};
use std::path::{Path, PathBuf};

use crate::project_assets::io_error;

use crate::project_assets::error::ProjectAssetsError;
use crate::project_assets::raw::RawAssets;
use crate::reference_choice::{ReferenceOrigin, file_version};
use borzoi_nuget::NuGetVersion;

/// The package name used for .NET Standard reference assemblies.
pub const NETSTANDARD_LIBRARY: &str = "NETStandard.Library";

/// Find the DLLs to compile against for framework `name` and target `tfm`. If the
/// assets file selects a directory inside a package, pass it as `package_ref_dir`. A
/// missing directory is an error.
///
/// Otherwise prefer a matching pack under `dotnet_root/packs` and fall back to
/// NuGet's package folders. For example, a newer SDK may need a downloaded pack to
/// target `net6.0`. We choose the highest matching version in the preferred location.
/// Windows desktop pack aliases and platform suffixes such as `-android` may fail to
/// match.
pub fn resolve_framework(
    dotnet_root: &Path,
    package_folders: &[PathBuf],
    name: &str,
    tfm: &str,
    package_ref_dir: Option<&str>,
    observer: &Observer,
) -> Result<Vec<PathBuf>, ProjectAssetsError> {
    let found = find_framework(
        dotnet_root,
        package_folders,
        name,
        tfm,
        package_ref_dir,
        observer,
    )?;
    Ok(found.dlls)
}

/// What [`resolve_framework`] finds.
pub(crate) struct FoundFramework {
    pub(crate) dlls: Vec<PathBuf>,
    source: FrameworkSource,
}

enum FrameworkSource {
    /// The package that the restore selected.
    Package,
    /// A targeting pack, in the highest version that we found.
    Pack {
        version: String,
        /// The one pack under `dotnet_root/packs` that has the target framework.
        only_one_in_the_sdk: bool,
    },
}

impl FoundFramework {
    /// Whether the build uses this version of the framework `name`. It uses the one
    /// that the SDK names, or that the project does. Where that isn't under
    /// `dotnet_root/packs`, the restore gets it, as a download or as a package, and
    /// `assets` names it. So if `assets` doesn't, it's one of those there.
    pub(crate) fn is_the_builds(&self, name: &str, assets: &RawAssets, tfm: &str) -> bool {
        let (version, only_one_in_the_sdk) = match &self.source {
            FrameworkSource::Package => return true,
            FrameworkSource::Pack {
                version,
                only_one_in_the_sdk,
            } => (version, only_one_in_the_sdk),
        };
        let pack = format!("{name}.Ref");
        // `[8.0.31, 8.0.31]`, a range that holds one version.
        let downloaded = assets
            .project
            .frameworks
            .get(tfm)
            .into_iter()
            .flat_map(|framework| &framework.download_dependencies)
            .filter(|download| download.name.eq_ignore_ascii_case(&pack))
            .flat_map(|download| download.version.trim_matches(['[', ']']).split(','))
            .map(str::trim);
        // `Microsoft.NETCore.App.Ref/8.0.31`.
        let packages = assets.libraries.keys().filter_map(|library| {
            let (id, version) = library.split_once('/')?;
            id.eq_ignore_ascii_case(&pack).then_some(version)
        });
        let named: Vec<&str> = downloaded.chain(packages).collect();
        if named.is_empty() {
            return *only_one_in_the_sdk;
        }
        named.iter().all(|named| named == version)
    }
}

/// [`resolve_framework`], saying where it found the DLLs.
pub(crate) fn find_framework(
    dotnet_root: &Path,
    package_folders: &[PathBuf],
    name: &str,
    tfm: &str,
    package_ref_dir: Option<&str>,
    observer: &Observer,
) -> Result<FoundFramework, ProjectAssetsError> {
    // A framework whose reference assemblies ship inside an ordinary package
    // rather than a targeting pack: `NETStandard.Library` puts them beside the
    // `build` asset NuGet selected. The caller read that directory out of the
    // assets file — package version and asset TFM are both NuGet's choices —
    // so it is used verbatim. (netstandard2.1 does have a
    // `NETStandard.Library.Ref` pack, which the standard probe below finds,
    // hence "try, then fall through".)
    // Authoritative when present: the caller found the assets file's own
    // selection, so a *missing* directory (a stale or half-cleared package
    // cache) is a miss, never a reason to substitute a targeting pack. The
    // wrong BCL resolves names the compiler rejects; no BCL merely defers.
    if let Some(package_ref_dir) = package_ref_dir {
        return match package_ref_dlls(package_folders, package_ref_dir, observer)? {
            Some(dlls) => Ok(FoundFramework {
                dlls,
                source: FrameworkSource::Package,
            }),
            None => Err(ProjectAssetsError::FrameworkPackNotFound {
                name: name.to_string(),
                searched: PathBuf::from(package_ref_dir),
            }),
        };
    }
    // The SDK's bundled pack is authoritative; the NuGet-restored targeting
    // packs (lowercased `{name}.ref` under each package folder) are fallbacks
    // searched only when the SDK pack lacks this TFM. `sdk_pack` doubles as the
    // `searched` path reported when nothing exists at all.
    let sdk_pack = dotnet_root.join("packs").join(format!("{name}.Ref"));
    let nuget_dir = format!("{}.ref", name.to_lowercase());
    let nuget_roots: Vec<PathBuf> = package_folders
        .iter()
        .map(|pf| pf.join(&nuget_dir))
        .collect();

    // Scan the SDK pack first; if it has the TFM, it wins outright. Otherwise
    // fall back to the NuGet roots.
    let (sdk_existed, sdk_best, sdk_packs) =
        best_version_with_tfm(std::slice::from_ref(&sdk_pack), tfm, observer)?;
    let version_dir = match sdk_best {
        Some((_, dir)) => dir,
        None => {
            let (nuget_existed, nuget_best, _) =
                best_version_with_tfm(&nuget_roots, tfm, observer)?;
            match nuget_best {
                Some((_, dir)) => dir,
                // A pack dir existed but held no matching TFM vs. no candidate
                // dir at all (the framework isn't installed anywhere we look).
                None if sdk_existed || nuget_existed => {
                    return Err(ProjectAssetsError::FrameworkRefForTfmMissing {
                        name: name.to_string(),
                        tfm: tfm.to_string(),
                    });
                }
                None => {
                    return Err(ProjectAssetsError::FrameworkPackNotFound {
                        name: name.to_string(),
                        searched: sdk_pack,
                    });
                }
            }
        }
    };

    let ref_dir = version_dir.join("ref").join(tfm);
    let version = version_dir.file_name().unwrap_or_default();
    Ok(FoundFramework {
        dlls: dlls_in(&ref_dir, observer)?,
        source: FrameworkSource::Pack {
            version: version.to_string_lossy().into_owned(),
            only_one_in_the_sdk: sdk_packs == 1,
        },
    })
}

/// The `*.dll` entries of `dir`, sorted.
fn dlls_in(dir: &Path, observer: &Observer) -> Result<Vec<PathBuf>, ProjectAssetsError> {
    let io = |e| ProjectAssetsError::Io {
        path: dir.to_path_buf(),
        source: io_error(e),
    };
    let mut dlls = Vec::new();
    for entry in msbuild_observed::read_dir(observer, dir).map_err(io)? {
        let path = entry.map_err(io)?.path;
        if path.extension().is_some_and(|ext| ext == "dll") {
            dlls.push(path);
        }
    }
    dlls.sort();
    Ok(dlls)
}

/// A package's own reference assemblies at the directory the assets file
/// selected (`netstandard.library/2.0.3/build/netstandard2.0/ref`), under
/// whichever package folder holds it. `None` when none does, so the caller
/// falls through to the targeting-pack probe.
fn package_ref_dlls(
    package_folders: &[PathBuf],
    package_ref_dir: &str,
    observer: &Observer,
) -> Result<Option<Vec<PathBuf>>, ProjectAssetsError> {
    for folder in package_folders {
        let ref_dir = folder.join(package_ref_dir);
        if !msbuild_observed::is_dir(observer, &ref_dir) {
            continue;
        }
        return dlls_in(&ref_dir, observer).map(Some);
    }
    Ok(None)
}

/// Where the SDK's rule for two DLLs of one name takes `framework_dll`'s versions
/// from. A targeting pack lists its DLLs in `data/FrameworkList.xml`, each with its
/// versions, and the SDK goes by those, not by the DLL. The build doesn't reference
/// a DLL that the list doesn't have.
pub(crate) fn origin_of(framework_dll: &Path, observer: &Observer) -> ReferenceOrigin {
    // `<pack>/ref/<tfm>/<name>.dll`.
    let Some(pack) = framework_dll.ancestors().nth(3) else {
        return ReferenceOrigin::FrameworkPackage;
    };
    let list = pack.join("data").join("FrameworkList.xml");
    let Ok(list) = msbuild_observed::read_to_string(observer, &list) else {
        return ReferenceOrigin::FrameworkPackage;
    };
    let Ok(list) = roxmltree::Document::parse(&list) else {
        return ReferenceOrigin::Elsewhere;
    };
    let entry = list.descendants().find(|entry| {
        entry.has_tag_name("File")
            && entry
                .attribute("Path")
                .is_some_and(|path| pack.join(path) == framework_dll)
    });
    let version = |name: &str| file_version(entry?.attribute(name)?);
    match version("AssemblyVersion") {
        Some([major, minor, build, revision]) => ReferenceOrigin::TargetingPack {
            version: borzoi_assembly::Version {
                major,
                minor,
                build,
                revision,
            },
            file_version: version("FileVersion"),
        },
        None => ReferenceOrigin::Elsewhere,
    }
}

/// Could the framework that `framework_dll` belongs to say that it replaces
/// version `version` of the package `id`? The build then uses the framework's DLL
/// in place of the package's, even if the package's has the higher version.
///
/// A targeting pack lists the packages it replaces, each up to a version, in
/// `data/PackageOverrides.txt`. The older frameworks, which are packages
/// themselves, have no such file. The SDK holds their lists, which go no further
/// than version 4.4.0 of any package
/// (`Microsoft.NET.DefaultPackageConflictOverrides.targets`).
pub(crate) fn may_replace(
    framework_dll: &Path,
    id: &str,
    version: &str,
    observer: &Observer,
) -> bool {
    let Ok(version) = NuGetVersion::parse(version) else {
        return true;
    };
    let mut folders = framework_dll.ancestors().skip(1);
    let folder = |folder: Option<&Path>, name: &str| {
        folder
            .and_then(Path::file_name)
            .is_some_and(|folder| folder.eq_ignore_ascii_case(name))
    };
    // `netstandard.library/<version>/build/<tfm>/ref/<name>.dll`, or
    // `microsoft.netcore.app/<version>/ref/<tfm>/<name>.dll`.
    let is_package = folder(folders.clone().next(), "ref")
        || folder(folders.clone().nth(3), "Microsoft.NETCore.App");
    if is_package {
        return version <= NuGetVersion::parse("4.4.0").expect("a version");
    }
    // `<pack>/ref/<tfm>/<name>.dll`.
    let overrides = folders
        .nth(2)
        .map(|pack| pack.join("data").join("PackageOverrides.txt"));
    let Some(Ok(overrides)) =
        overrides.map(|path| msbuild_observed::read_to_string(observer, &path))
    else {
        return true;
    };
    // The SDK's task splits the file at these.
    overrides
        .split([';', ' ', '\r', '\n'])
        .filter_map(|entry| entry.trim().split_once('|'))
        .filter(|(replaced, _)| replaced.eq_ignore_ascii_case(id))
        .any(|(_, up_to)| NuGetVersion::parse(up_to).map_or(true, |up_to| version <= up_to))
}

/// Scan each candidate `{name}.Ref` root for the highest version directory whose
/// `ref/{tfm}/` exists. Returns `(any_root_existed, best, matching)` —
/// `any_root_existed` distinguishes "no candidate dir present at all" from "present
/// but holding no matching TFM", so the caller can pick the right error, and
/// `matching` counts the version directories that match.
fn best_version_with_tfm(
    roots: &[PathBuf],
    tfm: &str,
    observer: &Observer,
) -> Result<(bool, BestVersion, usize), ProjectAssetsError> {
    let mut matching = 0;
    let mut best: BestVersion = None;
    let mut any_root_existed = false;
    for root in roots {
        let entries = match msbuild_observed::read_dir(observer, root) {
            Ok(e) => e,
            Err(e) if e.is_absent() => continue,
            Err(e) => {
                return Err(ProjectAssetsError::Io {
                    path: root.clone(),
                    source: io_error(e),
                });
            }
        };
        any_root_existed = true;
        for entry in entries {
            let entry = entry.map_err(|e| ProjectAssetsError::Io {
                path: root.clone(),
                source: io_error(e),
            })?;
            let path = entry.path;
            let Some(version) = parse_version(entry.name.to_string_lossy().as_ref()) else {
                continue;
            };
            if !msbuild_observed::is_dir(observer, &path.join("ref").join(tfm)) {
                continue;
            }
            matching += 1;
            match &best {
                Some((best_v, _)) if best_v >= &version => {}
                _ => best = Some((version, path)),
            }
        }
    }
    Ok((any_root_existed, best, matching))
}

/// Sort key for a ref-pack version directory.
///
/// Components in order of significance:
/// 1. Numeric `MAJOR.MINOR.PATCH...` parts (lex over `Vec<u32>` matches numeric order).
/// 2. `is_stable`: stable releases sort above prereleases sharing the same numeric prefix
///    (SemVer §11: `1.0.0-alpha < 1.0.0`).
/// 3. `prerelease`: lexical tiebreaker among prereleases (`-alpha < -beta`). Not a full
///    SemVer §11.4 prerelease comparator — close enough for picking the highest installed
///    preview when multiple coexist.
type VersionKey = (Vec<u32>, bool, String);

/// A version and its directory.
type BestVersion = Option<(VersionKey, PathBuf)>;

/// Parse a ref-pack directory name into a sort key, accepting SemVer prerelease
/// suffixes like `10.0.0-preview.7.25380.108`. Returns `None` if the leading
/// dot-separated numeric portion is empty or unparseable.
fn parse_version(s: &str) -> Option<VersionKey> {
    let (numeric, prerelease) = match s.split_once('-') {
        Some((n, p)) => (n, Some(p)),
        None => (s, None),
    };
    let parts: Result<Vec<u32>, _> = numeric.split('.').map(|p| p.parse::<u32>()).collect();
    let parts = parts.ok()?;
    if parts.is_empty() {
        return None;
    }
    Some((
        parts,
        prerelease.is_none(),
        prerelease.unwrap_or("").to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use crate::observed::Unobserved;

    /// We take the highest pack, and the build takes the one that the SDK or the
    /// project names. Only what the restore downloaded, or a single pack in the SDK's
    /// folder, says that they're one.
    #[test]
    fn a_pack_is_the_builds_only_if_the_restore_or_the_sdk_says_so() {
        let download = |version: &str| {
            format!(
                r#""downloadDependencies": [{{"name": "Y.Ref", "version": "[1.0.0]"}}, {{"name": "x.Ref", "version": "{version}"}}]"#
            )
        };
        let package = |version: &str| format!(r#""x.ref/{version}": {{"type": "package"}}"#);
        let none = String::new;
        for (sdk, nuget, downloads, packages, certain) in [
            (&["8.0.34"][..], &[][..], none(), none(), true),
            (&["8.0.31", "8.0.34"], &[], none(), none(), false),
            (
                &["8.0.34"],
                &["8.0.0"],
                download("[8.0.0, 8.0.0]"),
                none(),
                false,
            ),
            (&[], &["8.0.31"], download("[8.0.31, 8.0.31]"), none(), true),
            (&[], &["8.0.31"], download("[8.0.31]"), none(), true),
            (
                &[],
                &["8.0.31", "8.0.34"],
                download("[8.0.34, 8.0.34]"),
                none(),
                true,
            ),
            (
                &[],
                &["8.0.31", "8.0.34"],
                download("[8.0.31, 8.0.31]"),
                none(),
                false,
            ),
            (
                &[],
                &["8.0.31"],
                download("[8.0.30, 8.0.31]"),
                none(),
                false,
            ),
            (&[], &["8.0.31"], none(), none(), false),
            // What `UsePackageDownload=false` restores.
            (&["8.0.34"], &["8.0.0"], none(), package("8.0.0"), false),
            (&[], &["8.0.31"], none(), package("8.0.31"), true),
            (
                &[],
                &["8.0.31"],
                download("[8.0.31]"),
                package("8.0.30"),
                false,
            ),
        ] {
            let tmp = TempDir::new().unwrap();
            let folder = tmp.path().join("packages");
            let roots = [
                (tmp.path().join("dotnet/packs/X.Ref"), sdk),
                (folder.join("x.ref"), nuget),
            ];
            for (root, versions) in &roots {
                for version in *versions {
                    let refs = root.join(version).join("ref/net8.0");
                    fs::create_dir_all(&refs).unwrap();
                    fs::write(refs.join("X.dll"), b"").unwrap();
                }
            }
            // A pack for another framework doesn't count.
            fs::create_dir_all(roots[0].0.join("10.0.1/ref/net10.0")).unwrap();
            let found = super::find_framework(
                &tmp.path().join("dotnet"),
                std::slice::from_ref(&folder),
                "X",
                "net8.0",
                None,
                &Unobserved::Harness.msbuild_observer(),
            )
            .unwrap();
            let assets = format!(
                r#"{{"version": 3, "targets": {{}}, "libraries": {{{packages}}}, "packageFolders": {{}},
                    "project": {{"frameworks": {{"net8.0": {{{downloads}}}}}}}}}"#
            );
            let assets = serde_json::from_str(&assets).unwrap();
            assert_eq!(
                found.is_the_builds("X", &assets, "net8.0"),
                certain,
                "{sdk:?} {nuget:?} {downloads} {packages}"
            );
        }
    }

    /// netstandard2.0's reference assemblies ship inside the ordinary
    /// `netstandard.library` package, under `build/{tfm}/ref` — not in a
    /// targeting pack. Without this the composed set has no core library at
    /// all, and every imported name in such a project is unresolvable.
    ///
    /// The **selected** version, not the newest installed: MSBuild imports what
    /// the restore chose, so a newer copy beside it is a different reference set.
    #[test]
    fn netstandard_refs_come_from_the_packages_build_ref_directory() {
        let tmp = TempDir::new().unwrap();
        let pkgs = tmp.path().join("pkgs");
        let refs = pkgs
            .join("netstandard.library")
            .join("2.0.3")
            .join("build")
            .join("netstandard2.0")
            .join("ref");
        fs::create_dir_all(&refs).unwrap();
        fs::write(refs.join("netstandard.dll"), b"").unwrap();
        fs::write(refs.join("System.Runtime.dll"), b"").unwrap();
        fs::write(refs.join("notes.txt"), b"").unwrap();
        // A *newer* copy beside it, which the restore did not select.
        let newer = pkgs
            .join("netstandard.library")
            .join("2.9.9")
            .join("build")
            .join("netstandard2.0")
            .join("ref");
        fs::create_dir_all(&newer).unwrap();
        fs::write(newer.join("Unselected.dll"), b"").unwrap();

        let dlls = resolve_framework(
            &tmp.path().join("dotnet"),
            std::slice::from_ref(&pkgs),
            NETSTANDARD_LIBRARY,
            "netstandard2.0",
            Some("netstandard.library/2.0.3/build/netstandard2.0/ref"),
            &Unobserved::Harness.msbuild_observer(),
        )
        .expect("netstandard refs resolve from the package layout");
        assert_eq!(
            dlls,
            vec![
                refs.join("System.Runtime.dll"),
                refs.join("netstandard.dll")
            ]
        );
    }

    /// The assets file's own selection is authoritative: if the package
    /// directory it names is gone (a half-cleared cache), that is a miss.
    /// Substituting a targeting pack would hand a netstandard2.1 project the
    /// 2.1 BCL where the restore selected 2.0's, resolving APIs the compiler
    /// rejects; no BCL at all merely defers.
    #[test]
    fn a_missing_selected_package_does_not_fall_back_to_a_pack() {
        let tmp = TempDir::new().unwrap();
        let dotnet = tmp.path().join("dotnet");
        let pack = dotnet
            .join("packs")
            .join("NETStandard.Library.Ref")
            .join("2.1.0")
            .join("ref")
            .join("netstandard2.1");
        fs::create_dir_all(&pack).unwrap();
        fs::write(pack.join("netstandard.dll"), b"").unwrap();
        let pkgs = tmp.path().join("pkgs");
        fs::create_dir_all(&pkgs).unwrap();

        match resolve_framework(
            &dotnet,
            std::slice::from_ref(&pkgs),
            NETSTANDARD_LIBRARY,
            "netstandard2.1",
            Some("netstandard.library/2.0.3/build/netstandard2.0/ref"),
            &Unobserved::Harness.msbuild_observer(),
        ) {
            Err(ProjectAssetsError::FrameworkPackNotFound { name, .. }) => {
                assert_eq!(name, NETSTANDARD_LIBRARY);
            }
            other => panic!("expected the selected package to be authoritative, got {other:?}"),
        }
    }

    /// netstandard2.1 gets its BCL from a targeting pack, named by a real
    /// `frameworkReferences` entry and so carrying no package selection. The
    /// standard probe finds it, exactly as for `Microsoft.NETCore.App`.
    #[test]
    fn a_netstandard_targeting_pack_resolves_without_a_package_selection() {
        let tmp = TempDir::new().unwrap();
        let dotnet = tmp.path().join("dotnet");
        let pack = dotnet
            .join("packs")
            .join("NETStandard.Library.Ref")
            .join("2.1.0")
            .join("ref")
            .join("netstandard2.1");
        fs::create_dir_all(&pack).unwrap();
        fs::write(pack.join("netstandard.dll"), b"").unwrap();
        let pkgs = tmp.path().join("pkgs");
        fs::create_dir_all(&pkgs).unwrap();

        let dlls = resolve_framework(
            &dotnet,
            std::slice::from_ref(&pkgs),
            NETSTANDARD_LIBRARY,
            "netstandard2.1",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .expect("the targeting pack resolves");
        assert_eq!(dlls, vec![pack.join("netstandard.dll")]);
    }
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"").unwrap();
    }

    #[test]
    fn picks_highest_version_with_matching_tfm() {
        let tmp = TempDir::new().unwrap();
        let pack = tmp.path().join("packs/Microsoft.NETCore.App.Ref");
        touch(&pack.join("8.0.1/ref/net8.0/System.dll"));
        touch(&pack.join("8.0.11/ref/net8.0/System.dll"));
        touch(&pack.join("8.0.11/ref/net8.0/System.Console.dll"));

        let dlls = resolve_framework(
            tmp.path(),
            &[],
            "Microsoft.NETCore.App",
            "net8.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
        let expected = vec![
            pack.join("8.0.11/ref/net8.0/System.Console.dll"),
            pack.join("8.0.11/ref/net8.0/System.dll"),
        ];
        assert_eq!(dlls, expected);
    }

    #[test]
    fn unrelated_subdirs_are_ignored() {
        let tmp = TempDir::new().unwrap();
        let pack = tmp.path().join("packs/Microsoft.NETCore.App.Ref");
        touch(&pack.join("8.0.1/ref/net8.0/System.dll"));
        fs::create_dir_all(pack.join("not-a-version/ref/net8.0")).unwrap();
        touch(&pack.join("not-a-version/ref/net8.0/Ghost.dll"));

        let dlls = resolve_framework(
            tmp.path(),
            &[],
            "Microsoft.NETCore.App",
            "net8.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
        assert_eq!(dlls, vec![pack.join("8.0.1/ref/net8.0/System.dll")]);
    }

    #[test]
    fn versions_without_matching_tfm_are_skipped() {
        let tmp = TempDir::new().unwrap();
        let pack = tmp.path().join("packs/Microsoft.NETCore.App.Ref");
        touch(&pack.join("9.0.0/ref/net9.0/System.dll"));
        touch(&pack.join("8.0.1/ref/net8.0/System.dll"));

        let dlls = resolve_framework(
            tmp.path(),
            &[],
            "Microsoft.NETCore.App",
            "net8.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
        assert_eq!(dlls, vec![pack.join("8.0.1/ref/net8.0/System.dll")]);
    }

    #[test]
    fn non_dll_files_are_dropped() {
        let tmp = TempDir::new().unwrap();
        let pack = tmp.path().join("packs/Microsoft.NETCore.App.Ref");
        touch(&pack.join("8.0.1/ref/net8.0/System.dll"));
        touch(&pack.join("8.0.1/ref/net8.0/System.xml"));
        touch(&pack.join("8.0.1/ref/net8.0/FrameworkList.xml"));

        let dlls = resolve_framework(
            tmp.path(),
            &[],
            "Microsoft.NETCore.App",
            "net8.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
        assert_eq!(dlls, vec![pack.join("8.0.1/ref/net8.0/System.dll")]);
    }

    #[test]
    fn missing_pack_is_reported() {
        let tmp = TempDir::new().unwrap();
        match resolve_framework(
            tmp.path(),
            &[],
            "Microsoft.NETCore.App",
            "net8.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        ) {
            Err(ProjectAssetsError::FrameworkPackNotFound { name, searched }) => {
                assert_eq!(name, "Microsoft.NETCore.App");
                assert_eq!(searched, tmp.path().join("packs/Microsoft.NETCore.App.Ref"));
            }
            other => panic!("expected FrameworkPackNotFound, got {other:?}"),
        }
    }

    #[test]
    fn resolves_from_nuget_package_folder_when_sdk_pack_absent() {
        // The net6.0-targeting-pack-via-NuGet case: no SDK packs dir at all; the
        // ref pack lives under a NuGet package folder as `{name-lowercased}.ref`.
        let tmp = TempDir::new().unwrap();
        let nuget = tmp.path().join("nuget");
        touch(&nuget.join("microsoft.netcore.app.ref/6.0.36/ref/net6.0/System.Console.dll"));

        let dlls = resolve_framework(
            tmp.path(),
            std::slice::from_ref(&nuget),
            "Microsoft.NETCore.App",
            "net6.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
        assert_eq!(
            dlls,
            vec![nuget.join("microsoft.netcore.app.ref/6.0.36/ref/net6.0/System.Console.dll")]
        );
    }

    #[test]
    fn sdk_pack_lacking_tfm_falls_back_to_nuget() {
        // The real WoofWare shape: the SDK bundles only its own TFM's pack
        // (net10.0), while the project's net6.0 ref pack is in NuGet.
        let tmp = TempDir::new().unwrap();
        touch(
            &tmp.path()
                .join("packs/Microsoft.NETCore.App.Ref/10.0.0/ref/net10.0/System.dll"),
        );
        let nuget = tmp.path().join("nuget");
        touch(&nuget.join("microsoft.netcore.app.ref/6.0.36/ref/net6.0/System.dll"));

        let dlls = resolve_framework(
            tmp.path(),
            std::slice::from_ref(&nuget),
            "Microsoft.NETCore.App",
            "net6.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
        assert_eq!(
            dlls,
            vec![nuget.join("microsoft.netcore.app.ref/6.0.36/ref/net6.0/System.dll")]
        );
    }

    #[test]
    fn sdk_pack_wins_over_nuget_even_when_nuget_is_higher() {
        // The SDK's bundled pack is authoritative: when it has the TFM it wins
        // outright and the NuGet fallback is ignored, even if NuGet holds a
        // numerically-higher version. (Mirrors MSBuild: the bundled pack builds;
        // the downloadDependency only fills TFMs the SDK doesn't ship.)
        let tmp = TempDir::new().unwrap();
        touch(
            &tmp.path()
                .join("packs/Microsoft.NETCore.App.Ref/8.0.1/ref/net8.0/Sdk.dll"),
        );
        let nuget = tmp.path().join("nuget");
        touch(&nuget.join("microsoft.netcore.app.ref/8.0.36/ref/net8.0/Nuget.dll"));

        let dlls = resolve_framework(
            tmp.path(),
            std::slice::from_ref(&nuget),
            "Microsoft.NETCore.App",
            "net8.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
        assert_eq!(
            dlls,
            vec![
                tmp.path()
                    .join("packs/Microsoft.NETCore.App.Ref/8.0.1/ref/net8.0/Sdk.dll")
            ]
        );
    }

    #[test]
    fn tfm_missing_across_all_roots_is_reported() {
        // A nuget root exists but holds no matching tfm → RefForTfmMissing
        // (not PackNotFound, since a root did exist).
        let tmp = TempDir::new().unwrap();
        let nuget = tmp.path().join("nuget");
        touch(&nuget.join("microsoft.netcore.app.ref/9.0.0/ref/net9.0/System.dll"));

        match resolve_framework(
            tmp.path(),
            &[nuget],
            "Microsoft.NETCore.App",
            "net6.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        ) {
            Err(ProjectAssetsError::FrameworkRefForTfmMissing { tfm, .. }) => {
                assert_eq!(tfm, "net6.0");
            }
            other => panic!("expected FrameworkRefForTfmMissing, got {other:?}"),
        }
    }

    #[test]
    fn no_version_for_tfm_is_reported() {
        let tmp = TempDir::new().unwrap();
        let pack = tmp.path().join("packs/Microsoft.NETCore.App.Ref");
        touch(&pack.join("9.0.0/ref/net9.0/System.dll"));

        match resolve_framework(
            tmp.path(),
            &[],
            "Microsoft.NETCore.App",
            "net8.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        ) {
            Err(ProjectAssetsError::FrameworkRefForTfmMissing { name, tfm }) => {
                assert_eq!(name, "Microsoft.NETCore.App");
                assert_eq!(tfm, "net8.0");
            }
            other => panic!("expected FrameworkRefForTfmMissing, got {other:?}"),
        }
    }

    #[test]
    fn prerelease_version_is_accepted_when_only_option() {
        let tmp = TempDir::new().unwrap();
        let pack = tmp.path().join("packs/Microsoft.NETCore.App.Ref");
        touch(&pack.join("10.0.0-preview.7.25380.108/ref/net10.0/System.dll"));

        let dlls = resolve_framework(
            tmp.path(),
            &[],
            "Microsoft.NETCore.App",
            "net10.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
        assert_eq!(
            dlls,
            vec![pack.join("10.0.0-preview.7.25380.108/ref/net10.0/System.dll")]
        );
    }

    #[test]
    fn stable_version_beats_prerelease_with_same_numeric() {
        let tmp = TempDir::new().unwrap();
        let pack = tmp.path().join("packs/Microsoft.NETCore.App.Ref");
        touch(&pack.join("10.0.0-preview.7.25380.108/ref/net10.0/Preview.dll"));
        touch(&pack.join("10.0.0/ref/net10.0/Stable.dll"));

        let dlls = resolve_framework(
            tmp.path(),
            &[],
            "Microsoft.NETCore.App",
            "net10.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
        assert_eq!(dlls, vec![pack.join("10.0.0/ref/net10.0/Stable.dll")]);
    }

    #[test]
    fn higher_numeric_prerelease_beats_lower_stable() {
        // SemVer: 10.0.0-preview > 9.0.0 because the numeric prefix is larger.
        let tmp = TempDir::new().unwrap();
        let pack = tmp.path().join("packs/Microsoft.NETCore.App.Ref");
        touch(&pack.join("9.0.0/ref/net10.0/Old.dll"));
        touch(&pack.join("10.0.0-preview.7.25380.108/ref/net10.0/Preview.dll"));

        let dlls = resolve_framework(
            tmp.path(),
            &[],
            "Microsoft.NETCore.App",
            "net10.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
        assert_eq!(
            dlls,
            vec![pack.join("10.0.0-preview.7.25380.108/ref/net10.0/Preview.dll")]
        );
    }

    #[test]
    fn version_comparison_is_numeric_not_lexicographic() {
        // "10.0.1" > "9.0.0" numerically; lex order would prefer "9.0.0".
        let tmp = TempDir::new().unwrap();
        let pack = tmp.path().join("packs/Microsoft.NETCore.App.Ref");
        touch(&pack.join("9.0.0/ref/net8.0/Old.dll"));
        touch(&pack.join("10.0.1/ref/net8.0/New.dll"));

        let dlls = resolve_framework(
            tmp.path(),
            &[],
            "Microsoft.NETCore.App",
            "net8.0",
            None,
            &Unobserved::Harness.msbuild_observer(),
        )
        .unwrap();
        assert_eq!(dlls, vec![pack.join("10.0.1/ref/net8.0/New.dll")]);
    }
}
