//! Closure-wide TFM mapping for multi-TFM dispatch.
//!
//! When the LSP asks the C# sidecar to build a project's closure, each
//! project in it must be built as the build of its referencer builds it: for
//! a reference, MSBuild asks NuGet for the build of the referenced project
//! nearest the referencer's own framework
//! (`GetReferenceNearestTargetFrameworkTask`), comparing the frameworks each
//! build really targets, not the names (aliases) the projects give them.
//! The map produced here keys each closure node's path to the alias of the
//! build so chosen, and is consumed by the sidecar protocol layer and by the
//! graph walk's per-node TFM seeds (`docs/completed/multi-tfm-resolution-plan.md`).
//!
//! What is claimed: a node is named only where the frameworks its
//! referencers' builds and its own builds really target, as each project's
//! assets file records them ([`ProjectFrameworks::of`]), decide its build as
//! NuGet decides it (`nearest_alias`, through `borzoi_nuget`'s
//! `get_nearest`, which `framework_diff` holds to NuGet), every referencer
//! deciding the same one. Every other node is left out, and the sidecar
//! refuses a closure with a node left out.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use borzoi_nuget::NuGetFramework;

use crate::project_assets::enumerate::lookup_target_for_tfm;
use crate::project_assets::error::ProjectAssetsError;
use crate::project_assets::raw::RawAssets;

/// One of a project's builds, as its assets file records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredFramework {
    /// The project's `TargetFramework` for the build, as it declares it.
    pub alias: String,
    /// The framework the build really targets, in short form, platform and
    /// platform version included (`net10.0-windows10.0.19041`).
    pub effective: String,
}

/// A project's builds, and the projects each one references, as the
/// project's own assets file records them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectFrameworks {
    pub frameworks: Vec<DeclaredFramework>,
    /// The projects each build references, by alias, each by its path with
    /// `.` and `..` resolved by their text ([`Self::of`]).
    pub references: BTreeMap<String, Vec<PathBuf>>,
}

impl ProjectFrameworks {
    /// Read off `assets`, the assets file of the project in `project_dir`.
    /// Each entry of `project.frameworks` is one build: the .NET 10 SDK's
    /// NuGet keys it by the alias and records the framework as `framework`;
    /// earlier ones key it by the framework and record the alias as
    /// `targetAlias`. A build's references are the projects its `targets`
    /// entry (keyed as `project.frameworks` is) lists: its own
    /// `<ProjectReference>`s and every project they bring, private ones
    /// included, which the SDK makes references of the build too
    /// (`IncludeTransitiveProjectReferences`).
    pub fn of(assets: &RawAssets, project_dir: &Path) -> Self {
        let mut out = ProjectFrameworks::default();
        for (key, framework) in &assets.project.frameworks {
            let alias = framework
                .target_alias
                .clone()
                .unwrap_or_else(|| key.clone());
            let effective = framework.framework.clone().unwrap_or_else(|| key.clone());
            let references = assets
                .targets
                .get(key)
                .into_iter()
                .flatten()
                .filter(|(_, entry)| entry.kind == "project")
                .filter_map(|(name_version, _)| {
                    let library = assets.libraries.get(name_version)?;
                    let rel = library
                        .msbuild_project
                        .as_deref()
                        .or(library.path.as_deref())?;
                    Some(lexical(&project_dir.join(rel)))
                })
                .collect();
            out.references.insert(alias.clone(), references);
            out.frameworks.push(DeclaredFramework { alias, effective });
        }
        out
    }

    /// The framework the build `alias` really targets.
    fn effective(&self, alias: &str) -> Option<&str> {
        self.frameworks
            .iter()
            .find(|f| f.alias == alias)
            .map(|f| f.effective.as_str())
    }
}

/// A framework as `borzoi_nuget` parses it, where its compatibility with the
/// others is exact (`NuGetFramework::is_resolver_project_framework`).
fn modelled(framework: &str) -> Option<NuGetFramework> {
    NuGetFramework::parse(framework)
        .ok()
        .filter(NuGetFramework::is_resolver_project_framework)
}

/// The alias of the build of `producer` that a build targeting `consumer`
/// (the framework it really targets) references, as NuGet chooses it: the
/// nearest of the producer's builds by the frameworks they really target.
/// `None` where NuGet would choose none, where a framework on either side is
/// outside what `borzoi_nuget` models, and where another build targets a
/// framework NuGet cannot tell from the chosen one, so that the framework
/// would not decide the alias.
pub(super) fn nearest_alias(consumer: &str, producer: &ProjectFrameworks) -> Option<String> {
    let consumer = modelled(consumer)?;
    let candidates: Vec<NuGetFramework> = producer
        .frameworks
        .iter()
        .map(|f| modelled(&f.effective))
        .collect::<Option<_>>()?;
    let chosen = NuGetFramework::get_nearest(&consumer, &candidates)?;
    let interchangeable = candidates.iter().enumerate().any(|(i, other)| {
        i != chosen
            && NuGetFramework::is_compatible(other, &candidates[chosen])
            && NuGetFramework::is_compatible(&candidates[chosen], other)
    });
    (!interchangeable).then(|| producer.frameworks[chosen].alias.clone())
}

/// `path` with `.` and `..` segments resolved by their text.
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

/// Map each project of the closure of the project at `top_project_path`,
/// built as `consumer_tfm` (an alias of its own), to the alias of the build
/// of it that build references, where that is decided (`nearest_alias`),
/// with the top under `consumer_tfm`.
///
/// `top_assets` is the top's assets file, and `load` reads another project's
/// ([`ProjectFrameworks::of`]), `None` where it cannot. The closure is walked
/// through the references each project's own assets file records for the
/// build chosen for it, which are the projects that build references, its
/// transitive ones included. A project is named only where every project that
/// references it is named and each chooses the same build of it (MSBuild
/// builds a project once for each build of it chosen, and the sidecar emits
/// one); a project whose own assets
/// cannot be read is not, nor is any it alone leads to. Where the top's
/// restore recorded a project (`targets`), the framework it recorded must be
/// the chosen build's, or the files were restored apart and the project is
/// left out.
///
/// # Errors
///
/// `TargetForTfmMissing` when the top's `targets` has no entry for
/// `consumer_tfm`, and `ConsumerFrameworkMissing` when `consumer_tfm` is none
/// of the top's builds. A project that cannot be decided is left out, not an
/// error.
pub fn transitive_project_tfms(
    top_assets: &RawAssets,
    consumer_tfm: &str,
    top_project_path: &Path,
    load: &mut dyn FnMut(&Path) -> Option<ProjectFrameworks>,
) -> Result<BTreeMap<PathBuf, String>, ProjectAssetsError> {
    let target = lookup_target_for_tfm(top_assets, consumer_tfm)?;
    let project_dir = top_project_path
        .parent()
        .expect("top project path has a parent directory");
    let top = ProjectFrameworks::of(top_assets, project_dir);
    if top.effective(consumer_tfm).is_none() {
        return Err(ProjectAssetsError::ConsumerFrameworkMissing {
            tfm: consumer_tfm.to_string(),
        });
    }
    // What the top's restore recorded for each project it reached.
    let recorded: BTreeMap<PathBuf, Option<NuGetFramework>> = target
        .iter()
        .filter(|(_, entry)| entry.kind == "project")
        .filter_map(|(name_version, entry)| {
            let library = top_assets.libraries.get(name_version)?;
            let rel = library
                .msbuild_project
                .as_deref()
                .or(library.path.as_deref())?;
            let framework = entry
                .framework
                .as_deref()
                .and_then(|f| NuGetFramework::parse(f).ok());
            Some((lexical(&project_dir.join(rel)), framework))
        })
        .collect();
    let top_key = lexical(top_project_path);
    let mut projects: BTreeMap<PathBuf, Option<ProjectFrameworks>> = BTreeMap::new();
    projects.insert(top_key.clone(), Some(top));
    let mut chosen: BTreeMap<PathBuf, Option<String>> = BTreeMap::new();
    chosen.insert(top_key.clone(), Some(consumer_tfm.to_string()));
    // Each round recomputes every choice from the last round's; a choice is
    // the agreement of every vote it gets. The walk settles once the
    // choices stop moving, and a graph that does not settle (a reference
    // cycle, which MSBuild refuses) names nothing past the top.
    let mut settled = false;
    for _ in 0..64 {
        let mut votes: BTreeMap<PathBuf, BTreeSet<Option<String>>> = BTreeMap::new();
        for (path, choice) in &chosen {
            let Some(Some(project)) = projects.get(path).cloned() else {
                continue;
            };
            match choice {
                Some(alias) => {
                    let consumer = project.effective(alias).map(str::to_string);
                    for reference in project.references.get(alias).into_iter().flatten() {
                        let key = lexical(reference);
                        let producer = projects
                            .entry(key.clone())
                            .or_insert_with(|| load(&key))
                            .as_ref();
                        let vote = match (&consumer, producer) {
                            (Some(consumer), Some(producer)) => nearest_alias(consumer, producer),
                            _ => None,
                        };
                        votes.entry(key).or_default().insert(vote);
                    }
                }
                // Which build of an undecided project the build reads is
                // unknown, so none of what any of its builds references is
                // decided.
                None => {
                    for reference in project.references.values().flatten() {
                        let key = lexical(reference);
                        projects.entry(key.clone()).or_insert_with(|| load(&key));
                        votes.entry(key).or_default().insert(None);
                    }
                }
            }
        }
        let mut next: BTreeMap<PathBuf, Option<String>> = BTreeMap::new();
        next.insert(top_key.clone(), Some(consumer_tfm.to_string()));
        for (path, votes) in votes {
            if path == top_key {
                continue;
            }
            let agreed = match votes.into_iter().collect::<Vec<_>>().as_slice() {
                [Some(alias)] => Some(alias.clone()),
                _ => None,
            };
            next.insert(path, agreed);
        }
        if next == chosen {
            settled = true;
            break;
        }
        chosen = next;
    }
    let mut out = BTreeMap::new();
    out.insert(top_project_path.to_path_buf(), consumer_tfm.to_string());
    if !settled {
        return Ok(out);
    }
    for (path, alias) in chosen {
        let Some(alias) = alias else { continue };
        if path == top_key {
            continue;
        }
        let effective = projects
            .get(&path)
            .and_then(Option::as_ref)
            .and_then(|p| p.effective(&alias))
            .and_then(modelled);
        let agrees_with_the_record = match (recorded.get(&path), &effective) {
            (None, _) => true,
            (Some(Some(recorded)), Some(effective)) => {
                recorded
                    .framework()
                    .eq_ignore_ascii_case(effective.framework())
                    && recorded.version_string() == effective.version_string()
            }
            (Some(_), _) => false,
        };
        if effective.is_some() && agrees_with_the_record {
            out.insert(path, alias);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_assets::raw::{RawLibrary, RawProject, RawProjectFramework, RawTargetEntry};
    use proptest::prelude::*;

    /// A project a build references, as its `targets` entry records it: the
    /// project's name, its file's path relative to the referencing project's
    /// directory, and the framework the restore recorded for it.
    type Recorded<'a> = (&'a str, &'a str, &'a str);

    /// One build of a synthetic assets file: the `project.frameworks` key,
    /// the `framework` it records (the .NET 10 SDK's shape) or none (the key
    /// is the framework, an earlier SDK's), its alias, and the projects its
    /// `targets` entry lists.
    struct Build<'a> {
        key: &'a str,
        framework: Option<&'a str>,
        alias: &'a str,
        references: &'a [Recorded<'a>],
    }

    /// The .NET 10 SDK's shape: keyed by alias, with the framework recorded.
    fn build<'a>(alias: &'a str, framework: &'a str, references: &'a [Recorded<'a>]) -> Build<'a> {
        Build {
            key: alias,
            framework: Some(framework),
            alias,
            references,
        }
    }

    fn assets(builds: &[Build<'_>]) -> RawAssets {
        let mut targets = BTreeMap::new();
        let mut libraries = BTreeMap::new();
        for b in builds {
            let mut target = BTreeMap::new();
            for (name, rel, framework) in b.references {
                target.insert(
                    format!("{name}/1.0.0"),
                    RawTargetEntry {
                        kind: "project".to_string(),
                        compile: None,
                        build: None,
                        framework: Some(framework.to_string()),
                    },
                );
                libraries.insert(
                    format!("{name}/1.0.0"),
                    RawLibrary {
                        kind: "project".to_string(),
                        path: Some(rel.to_string()),
                        msbuild_project: Some(rel.to_string()),
                    },
                );
            }
            targets.insert(b.key.to_string(), target);
        }
        RawAssets {
            version: 3,
            targets,
            libraries,
            package_folders: vec![PathBuf::from("/pkgs/")],
            project: RawProject {
                frameworks: builds
                    .iter()
                    .map(|b| {
                        (
                            b.key.to_string(),
                            RawProjectFramework {
                                framework: b.framework.map(str::to_string),
                                target_alias: Some(b.alias.to_string()),
                                framework_references: BTreeMap::new(),
                            },
                        )
                    })
                    .collect(),
            },
        }
    }

    fn frameworks(builds: &[(&str, &str)]) -> ProjectFrameworks {
        ProjectFrameworks {
            frameworks: builds
                .iter()
                .map(|(alias, effective)| DeclaredFramework {
                    alias: alias.to_string(),
                    effective: effective.to_string(),
                })
                .collect(),
            references: BTreeMap::new(),
        }
    }

    /// #2032: a Windows 7.0 build references a project whose Windows build
    /// targets 10.0.19041. The aliases match, the frameworks do not, and
    /// NuGet chooses the plain build, as MSBuild does (SDK 10.0.401).
    #[test]
    fn the_build_is_chosen_by_what_it_targets_not_by_its_alias() {
        let producer = frameworks(&[
            ("net10.0", "net10.0"),
            ("net10.0-windows", "net10.0-windows10.0.19041"),
        ]);
        assert_eq!(
            nearest_alias("net10.0-windows7.0", &producer).as_deref(),
            Some("net10.0")
        );
        assert_eq!(
            nearest_alias("net10.0-windows10.0.19041", &producer).as_deref(),
            Some("net10.0-windows")
        );
        let browser = frameworks(&[
            ("net10.0", "net10.0"),
            ("net10.0-browser", "net10.0-browser2.0"),
        ]);
        assert_eq!(
            nearest_alias("net10.0-browser1.0", &browser).as_deref(),
            Some("net10.0")
        );
    }

    /// An alias names nothing: one spelt as another framework's, or in
    /// another case, is the build of the framework it records.
    #[test]
    fn an_alias_is_only_a_name() {
        let producer = frameworks(&[("NET8.0", "net8.0"), ("banana", "net10.0")]);
        assert_eq!(
            nearest_alias("net10.0", &producer).as_deref(),
            Some("banana")
        );
        assert_eq!(
            nearest_alias("net9.0", &producer).as_deref(),
            Some("NET8.0")
        );
    }

    /// NuGet's choice between families and versions, and none where nothing
    /// is compatible.
    #[test]
    fn the_nearest_compatible_build_is_chosen() {
        let producer = frameworks(&[
            ("netstandard2.0", "netstandard2.0"),
            ("net8.0", "net8.0"),
            ("net10.0", "net10.0"),
        ]);
        assert_eq!(
            nearest_alias("net10.0", &producer).as_deref(),
            Some("net10.0")
        );
        assert_eq!(
            nearest_alias("net9.0", &producer).as_deref(),
            Some("net8.0")
        );
        assert_eq!(
            nearest_alias("net6.0", &producer).as_deref(),
            Some("netstandard2.0")
        );
        assert_eq!(nearest_alias("netcoreapp1.0", &producer), None);
    }

    /// Two builds of one framework leave the alias undecided, and a framework
    /// `borzoi_nuget` does not model on either side declines.
    #[test]
    fn a_framework_that_does_not_decide_the_alias_declines() {
        let twins = frameworks(&[("net10.0", "net10.0"), ("other", "net10.0")]);
        assert_eq!(nearest_alias("net10.0", &twins), None);
        let foreign = frameworks(&[("net10.0", "net10.0"), ("droid", "monoandroid13.0")]);
        assert_eq!(nearest_alias("net10.0", &foreign), None);
        let plain = frameworks(&[("net10.0", "net10.0")]);
        assert_eq!(nearest_alias("monoandroid13.0", &plain), None);
    }

    /// Both SDKs' shapes of `project.frameworks` read as the same builds.
    #[test]
    fn both_shapes_of_the_assets_file_read_alike() {
        let lib: &[Recorded<'_>] = &[("Lib", "../Lib/Lib.csproj", ".NETCoreApp,Version=v10.0")];
        let ten = assets(&[build("net10.0-windows", "net10.0-windows7.0", lib)]);
        let eight = assets(&[Build {
            key: "net10.0-windows7.0",
            framework: None,
            alias: "net10.0-windows",
            references: lib,
        }]);
        let dir = Path::new("/r/App");
        assert_eq!(
            ProjectFrameworks::of(&ten, dir),
            ProjectFrameworks::of(&eight, dir)
        );
        assert_eq!(
            ProjectFrameworks::of(&ten, dir),
            ProjectFrameworks {
                frameworks: vec![DeclaredFramework {
                    alias: "net10.0-windows".to_string(),
                    effective: "net10.0-windows7.0".to_string(),
                }],
                references: BTreeMap::from([(
                    "net10.0-windows".to_string(),
                    vec![PathBuf::from("/r/Lib/Lib.csproj")]
                )]),
            }
        );
    }

    /// A walk from the top at `/r/App/App.fsproj`, whose assets are `top`,
    /// over `projects` (each project's path, and its assets).
    fn walk(
        top: &RawAssets,
        consumer: &str,
        projects: &[(&str, RawAssets)],
    ) -> Result<BTreeMap<PathBuf, String>, ProjectAssetsError> {
        let projects: BTreeMap<PathBuf, RawAssets> = projects
            .iter()
            .map(|(p, a)| (PathBuf::from(p), a.clone()))
            .collect();
        transitive_project_tfms(top, consumer, Path::new("/r/App/App.fsproj"), &mut |p| {
            projects
                .get(p)
                .map(|a| ProjectFrameworks::of(a, p.parent().unwrap()))
        })
    }

    fn map(entries: &[(&str, &str)]) -> BTreeMap<PathBuf, String> {
        entries
            .iter()
            .map(|(p, t)| (PathBuf::from(p), t.to_string()))
            .collect()
    }

    const V10: &str = ".NETCoreApp,Version=v10.0";

    /// The issue's shape through the walk: the reference is built plain, and
    /// a project it brings, which every build referencing it decides alike,
    /// is named.
    #[test]
    fn the_reference_is_built_as_its_framework_decides() {
        let top = assets(&[build(
            "net10.0-windows",
            "net10.0-windows7.0",
            &[
                ("Lib", "../Lib/Lib.csproj", V10),
                ("Deep", "../Deep/Deep.csproj", V10),
            ],
        )]);
        let lib = assets(&[
            build(
                "net10.0",
                "net10.0",
                &[("Deep", "../Deep/Deep.csproj", V10)],
            ),
            build("net10.0-windows", "net10.0-windows10.0.19041", &[]),
        ]);
        let deep = assets(&[build("net10.0", "net10.0", &[])]);
        assert_eq!(
            walk(
                &top,
                "net10.0-windows",
                &[("/r/Lib/Lib.csproj", lib), ("/r/Deep/Deep.csproj", deep)]
            )
            .unwrap(),
            map(&[
                ("/r/App/App.fsproj", "net10.0-windows"),
                ("/r/Lib/Lib.csproj", "net10.0"),
                ("/r/Deep/Deep.csproj", "net10.0"),
            ])
        );
    }

    /// A project two builds reference and choose apart is built twice by
    /// MSBuild, which one emit cannot stand for: here the top takes Deep's
    /// Windows build through the transitive reference and Lib its plain one.
    /// It is left out; the rest stay.
    #[test]
    fn a_project_chosen_apart_is_left_out() {
        let top = assets(&[build(
            "net10.0-windows",
            "net10.0-windows7.0",
            &[
                ("Lib", "../Lib/Lib.csproj", V10),
                ("Deep", "../Deep/Deep.csproj", V10),
            ],
        )]);
        let lib = assets(&[build(
            "net10.0",
            "net10.0",
            &[("Deep", "../Deep/Deep.csproj", V10)],
        )]);
        let deep = assets(&[
            build("net10.0", "net10.0", &[]),
            build("net10.0-windows", "net10.0-windows7.0", &[]),
        ]);
        assert_eq!(
            walk(
                &top,
                "net10.0-windows",
                &[("/r/Lib/Lib.csproj", lib), ("/r/Deep/Deep.csproj", deep)]
            )
            .unwrap(),
            map(&[
                ("/r/App/App.fsproj", "net10.0-windows"),
                ("/r/Lib/Lib.csproj", "net10.0"),
            ])
        );
    }

    /// A project whose own file does not read, and what it alone leads to,
    /// and one the top's restore recorded under another framework, are left
    /// out; the rest stay.
    #[test]
    fn an_undecided_project_is_left_out() {
        let top = assets(&[build(
            "net10.0",
            "net10.0",
            &[
                ("A", "../A/A.csproj", V10),
                ("Gone", "../Gone/Gone.csproj", V10),
                ("Stale", "../Stale/Stale.csproj", ".NETCoreApp,Version=v9.0"),
            ],
        )]);
        let a = assets(&[build("net10.0", "net10.0", &[])]);
        let stale = assets(&[build("net10.0", "net10.0", &[])]);
        assert_eq!(
            walk(
                &top,
                "net10.0",
                &[("/r/A/A.csproj", a), ("/r/Stale/Stale.csproj", stale)]
            )
            .unwrap(),
            map(&[
                ("/r/App/App.fsproj", "net10.0"),
                ("/r/A/A.csproj", "net10.0")
            ])
        );
    }

    /// A build the top's assets file has no entry for is an error.
    #[test]
    fn an_unknown_top_build_is_an_error() {
        let top = assets(&[build("net10.0", "net10.0", &[])]);
        assert!(walk(&top, "net8.0", &[]).is_err());
    }

    // ---- generated ----

    fn arb_framework() -> impl Strategy<Value = String> {
        prop_oneof![
            Just("net8.0".to_string()),
            Just("net10.0".to_string()),
            Just("netstandard2.0".to_string()),
            Just("netstandard2.1".to_string()),
            Just("net10.0-windows7.0".to_string()),
            Just("net10.0-windows10.0.19041".to_string()),
            Just("net8.0-windows7.0".to_string()),
            Just("net10.0-browser1.0".to_string()),
            Just("net10.0-browser2.0".to_string()),
            Just("net472".to_string()),
            Just("monoandroid13.0".to_string()),
        ]
    }

    proptest! {
        /// A named build is one NuGet deems compatible with the consumer,
        /// and no other build targets a framework interchangeable with it,
        /// so its framework decides its alias.
        #[test]
        fn a_named_build_is_the_one_nearest_build(
            consumer in arb_framework(),
            producer in proptest::collection::vec(arb_framework(), 1..4),
        ) {
            let builds: Vec<(String, String)> = producer
                .iter()
                .enumerate()
                .map(|(i, f)| (format!("alias{i}"), f.clone()))
                .collect();
            let declared = ProjectFrameworks {
                frameworks: builds
                    .iter()
                    .map(|(a, e)| DeclaredFramework { alias: a.clone(), effective: e.clone() })
                    .collect(),
                references: BTreeMap::new(),
            };
            if let Some(alias) = nearest_alias(&consumer, &declared) {
                let c = NuGetFramework::parse(&consumer).unwrap();
                let i = builds.iter().position(|(a, _)| *a == alias).unwrap();
                let named = NuGetFramework::parse(&builds[i].1).unwrap();
                prop_assert!(NuGetFramework::is_compatible(&c, &named));
                for (j, (_, other)) in builds.iter().enumerate() {
                    if j == i {
                        continue;
                    }
                    let other = NuGetFramework::parse(other).unwrap();
                    prop_assert!(
                        !(NuGetFramework::is_compatible(&other, &named)
                            && NuGetFramework::is_compatible(&named, &other))
                    );
                }
            }
        }
    }
}
