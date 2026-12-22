//! Test-only window onto the private `Condition` evaluator.
//!
//! Gated behind the `test-support` feature (see `Cargo.toml`) so it never
//! widens the crate's runtime public surface. It exists so the differential
//! integration tests (`tests/all/condition_diff.rs`, `tests/all/condition_properties.rs`)
//! can fuzz raw condition strings against the *real* MSBuild evaluator via
//! `tools/msbuild-condition-oracle` and assert the "certain-implies-exact"
//! property: whenever our evaluator commits to [`Outcome::True`] or
//! [`Outcome::False`], MSBuild agrees with that exact boolean; when we return
//! [`Outcome::Unsupported`] we make no claim (our conservative fail-safe).
//!
//! Only the pieces the differential needs are re-exported. [`evaluate`] treats
//! a reached `Exists` as [`Outcome::Unsupported`] (no file system);
//! [`evaluate_with_exists`] answers it from the file system, as the walk does.

pub use crate::condition::{Eval, Judgement, MAX_CONDITION_NESTING, Outcome, Throws, evaluate};
pub use crate::cost::WalkCosts;

/// Run `walk` and count the work it did on this thread ([`WalkCosts`]), so
/// that a test holds the walk's cost to a bound by counts, which no load on
/// the machine moves.
pub fn count_walk_costs<T>(walk: impl FnOnce() -> T) -> (T, WalkCosts) {
    crate::cost::take();
    let value = walk();
    (value, crate::cost::take())
}

/// A site an evaluation adopted from its second walk: its published span and
/// cause ([`second_walk_sites`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecondWalkSite {
    pub span: std::ops::Range<usize>,
    pub cause: crate::RejectionCause,
}

/// Run `walk` and the sites its evaluations adopted from a second walk
/// (`evaluator::rejection`'s module docs, "The second walk"): each a site
/// found only by holding a name refused then rebound certain (#1153).
///
/// Collection is per thread, and only inside `walk`: a panic out of it leaves
/// the collector idle, and a walk outside it records nothing.
pub fn second_walk_sites<T>(walk: impl FnOnce() -> T) -> (T, Vec<SecondWalkSite>) {
    struct Collecting;
    impl Drop for Collecting {
        fn drop(&mut self) {
            SECOND_WALK_SITES.with(|sites| sites.borrow_mut().take());
        }
    }
    SECOND_WALK_SITES.with(|sites| {
        let mut sites = sites.borrow_mut();
        assert!(sites.is_none(), "second-walk site collection does not nest");
        *sites = Some(Vec::new());
    });
    let collecting = Collecting;
    let value = walk();
    let sites = SECOND_WALK_SITES
        .with(|sites| sites.borrow_mut().take())
        .expect("collection lasts until the walk returns");
    drop(collecting);
    (value, sites)
}

/// Run `walk` with any [`second_walk_sites`] and [`published_sites`]
/// collection on this thread set aside, so that an evaluation run only to
/// check another (a reference one) adds nothing to them.
pub fn outside_second_walk_sites<T>(walk: impl FnOnce() -> T) -> T {
    struct Restore(Option<Vec<SecondWalkSite>>, Option<Vec<Vec<String>>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let (second, published) = (self.0.take(), self.1.take());
            SECOND_WALK_SITES.with(|sites| *sites.borrow_mut() = second);
            PUBLISHED_SITES.with(|sites| *sites.borrow_mut() = published);
        }
    }
    let _restore = Restore(
        SECOND_WALK_SITES.with(|sites| sites.borrow_mut().take()),
        PUBLISHED_SITES.with(|sites| sites.borrow_mut().take()),
    );
    walk()
}

/// Run `walk` as the walk would run if a rejection it judges were no claim:
/// on this thread, inside `walk`, every rejection site records nothing,
/// pushes no diagnostic and withdraws nothing, but for the kept ones (a file
/// MSBuild's loader certainly refuses, and an import the walk certainly
/// makes, from certain values, of a path that names no file it can load).
/// The variable
/// `BORZOI_WITHOUT_JUDGED_REJECTIONS`, set to anything, does the same for a
/// whole test run.
pub fn without_judged_rejections<T>(walk: impl FnOnce() -> T) -> T {
    crate::evaluator::rejection::without_judged_rejections(walk)
}

/// Run `walk` counting `WalkCosts::refusal_paths`, the census of a
/// narrower trigger for the second walk, which no other evaluation pays for.
pub fn with_refusal_census<T>(walk: impl FnOnce() -> T) -> T {
    crate::cost::with_census(walk)
}

/// Run `walk` and, for each evaluation it ran, the sites the evaluation
/// published, each spelt by its construct (file, span and text, before the
/// span is remapped to an import site) and cause: so that a sweep counts a
/// construct's repetitions where published spans cannot tell two constructs
/// apart.
pub fn published_sites<T>(walk: impl FnOnce() -> T) -> (T, Vec<Vec<String>>) {
    struct Collecting;
    impl Drop for Collecting {
        fn drop(&mut self) {
            PUBLISHED_SITES.with(|sites| sites.borrow_mut().take());
        }
    }
    PUBLISHED_SITES.with(|sites| {
        let mut sites = sites.borrow_mut();
        assert!(sites.is_none(), "published-site collection does not nest");
        *sites = Some(Vec::new());
    });
    let collecting = Collecting;
    let value = walk();
    let sites = PUBLISHED_SITES
        .with(|sites| sites.borrow_mut().take())
        .expect("collection lasts until the walk returns");
    drop(collecting);
    (value, sites)
}

thread_local! {
    /// The evaluations' sites [`published_sites`] is collecting on this
    /// thread, while it is.
    static PUBLISHED_SITES: std::cell::RefCell<Option<Vec<Vec<String>>>> =
        const { std::cell::RefCell::new(None) };
}

/// Record an evaluation's published sites, spelt by `sites` only where
/// [`published_sites`] is collecting.
pub(crate) fn record_published_sites(sites: impl FnOnce() -> Vec<String>) {
    PUBLISHED_SITES.with(|collected| {
        if let Some(collected) = collected.borrow_mut().as_mut() {
            collected.push(sites());
        }
    });
}

/// Whether no [`second_walk_sites`] is collecting on this thread.
pub fn second_walk_collector_idle() -> bool {
    SECOND_WALK_SITES.with(|sites| sites.borrow().is_none())
}

thread_local! {
    /// The causes [`second_walk_sites`] is collecting on this thread, while it
    /// is.
    static SECOND_WALK_SITES: std::cell::RefCell<Option<Vec<SecondWalkSite>>> =
        const { std::cell::RefCell::new(None) };
}

/// Record a site an evaluation adopted from its second walk, where
/// [`second_walk_sites`] is collecting.
pub(crate) fn record_second_walk_site(
    span: &std::ops::Range<usize>,
    cause: &crate::RejectionCause,
) {
    SECOND_WALK_SITES.with(|sites| {
        if let Some(sites) = sites.borrow_mut().as_mut() {
            sites.push(SecondWalkSite {
                span: span.clone(),
                cause: cause.clone(),
            });
        }
    });
}

/// The condition module's `judge` with no file system: what MSBuild makes of
/// `condition` without the values of the properties `uncertain` names.
pub fn judge(condition: &str, props: &PropertyMap, uncertain: &dyn Fn(&str) -> bool) -> Judgement {
    crate::condition::judge(
        condition,
        props,
        None,
        crate::condition::Site::ItemPass,
        uncertain,
    )
}
pub use crate::properties::MAX_EXPRESSION_NESTING;
pub use crate::properties::escaping::{escape, unescape};

/// Whether `atom` is one of the guards on the groups NuGet's restore writes
/// (`NUGET_GUARDS`), for the allocation count of
/// `tests/all/nuget_guard_allocations.rs`.
pub fn nuget_group_atom(atom: &str) -> bool {
    crate::nuget_group_atom(atom)
}
pub use crate::properties::path_fixup::worlds as path_fixup_worlds;
pub use crate::properties::{Issue, PropertyMap};
pub use crate::sdk_resolver::global_json::GLOBAL_JSON_MAX_DEPTH;

/// The walker's hand-rolled stand-in for an SDK `'$(Prop)' == 'true'` gate.
///
/// Exposed because a *reimplementation* of an MSBuild comparison is only as
/// good as the comparison it reproduces, and nothing about its call sites makes
/// that checkable: the walker reaches this predicate exactly when the SDK chain
/// is unavailable, which is exactly when there is no whole-project oracle to
/// diff against. Diffing the predicate itself against MSBuild's `==` is
/// therefore the only route — see `fsproj_directory_build_import_diff.rs`'s
/// `the_gate_predicate_matches_msbuild_equality`.
pub fn is_msbuild_true(value: &str) -> bool {
    crate::evaluator::is_msbuild_true(value)
}

/// Expand a property body and take the result to its **point of use** — i.e.
/// the string MSBuild's `Project.GetPropertyValue` hands back, which is
/// `UnescapeAll` of the value it stored (`ProjectProperty.cs:89`). That is the
/// quantity the `expand` oracle returns, so it is the one the differential
/// compares.
///
/// The escaped domain itself stays crate-private: a differential has no reason
/// to hold a half-evaluated value, and keeping `Escaped` unexported means no
/// consumer outside the evaluator can pick the wrong domain.
pub fn substitute(input: &str, props: &PropertyMap) -> (String, Vec<Issue>) {
    let (value, issues) = crate::properties::substitute(input, props);
    (value.into_ignoring_trust().unescape(), issues)
}

/// The values the rejection judgement tries a name it holds no value of as
/// holding, to see past a step that throws on its held value. A differential
/// that asks MSBuild whether such an expression returns on no value must ask
/// on these among its own, or it may count one the walk saw return as one
/// that never does.
pub fn values_tried_past_a_throw() -> Vec<&'static str> {
    crate::condition::past_a_throw().collect()
}

/// Names MSBuild computes for itself as initial properties — the predicate the
/// walker uses to decide that an undefined read of such a name is *not* exact.
///
/// Exposed so the SDK-chain decline attribution can classify blocking names
/// with the *same* rule production uses. A copy in the test would drift, and
/// its first drift is already known: `MSBuildIsRestoring` looks reserved by
/// prefix but is deliberately excluded, because build evaluation genuinely
/// leaves it unset.
pub fn is_toolset_initial_property_name(name: &str) -> bool {
    crate::evaluator::is_toolset_initial_property_name(&name.to_ascii_lowercase())
}

/// Whether MSBuild reserves `name` (case-insensitive): no document or
/// environment variable can set it. Exposed so the LSP's compiler-selector
/// coverage test exempts exactly the names nothing outside the SDK can write.
pub fn is_msbuild_reserved_name(name: &str) -> bool {
    crate::evaluator::is_msbuild_reserved_name(name)
}

/// The names MSBuild reserves, as MSBuild spells them: the list
/// [`is_msbuild_reserved_name`] and the rejection of a caller's reserved extra
/// property both read. Exposed so `tests/all/reserved_global_diff.rs` can hold it
/// to the installed MSBuild's own table in both directions.
pub const MSBUILD_RESERVED_NAMES: &[&str] = &crate::evaluator::MSBUILD_RESERVED_NAMES;

/// The names the walker takes MSBuild's toolset to define before evaluation
/// starts, lowercase. Exposed so `tests/all/toolset_predefined_names_diff.rs` can
/// hold the list to MSBuild in both directions.
pub const TOOLSET_PREDEFINED_NAMES: &[&str] = crate::evaluator::TOOLSET_PREDEFINED_NAMES;

/// Every property name `raw` references — the input to every trust scan in the
/// crate, exposed so `tests/all/property_reference_scan.rs` can hold it to the one
/// obligation that matters: it must never under-report relative to what
/// expansion actually reads.
pub fn property_references(raw: &str) -> Vec<&str> {
    crate::properties::property_references(raw).collect()
}

/// The `VisualStudioVersion` the walk seeds for the SDK in `version_dir`, or
/// `None` where it seeds none. Exposed so
/// `tests/all/toolset_visual_studio_version_diff.rs` can hold it to each installed
/// SDK's MSBuild.
pub fn toolset_visual_studio_version(version_dir: &std::path::Path) -> Option<&'static str> {
    crate::evaluator::toolset_visual_studio_version(version_dir)
}

/// The `MSBuildAssemblyVersion` the walk seeds for the SDK in `version_dir`,
/// or `None` where it seeds none. Exposed so
/// `tests/all/toolset_visual_studio_version_diff.rs` can hold it to each installed
/// SDK's MSBuild.
pub fn toolset_assembly_version(version_dir: &std::path::Path) -> Option<&'static str> {
    crate::evaluator::toolset_assembly_version(version_dir)
}

/// The feature band the workload locators take the host SDK `version` to be
/// in (`SdkFeatureBand`), or `None` where they decline. Exposed so
/// `tests/all/workload_locator_diff.rs` can hold it to the resolver's.
pub fn workload_feature_band(version: &str) -> Option<String> {
    crate::sdk_resolver::workloads::feature_band_of(version)
}

/// Whether the workload locators take `version` as a host SDK version, or
/// decline it. Exposed for the same differential.
pub fn workload_accepts_host_version(version: &str) -> bool {
    crate::sdk_resolver::workloads::accepts_host_version(version)
}

/// The order the workload locators put the feature bands of `a` and `b` in,
/// or `None` where either declines. Exposed for the same differential.
pub fn compare_workload_feature_bands(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    crate::sdk_resolver::workloads::compare_feature_bands(a, b)
}

/// Whether the workload locators pick among manifest version directories
/// named `names` (more than one) rather than decline: each a name whose
/// comparison they certify, and no two tied at the top. Exposed for the same
/// differential.
pub fn workload_manifest_versions_are_told_apart(names: &[&str]) -> bool {
    crate::sdk_resolver::workloads::manifest_versions_are_told_apart(names)
}

/// Evaluate `condition` with `Exists('…')` answered from the file system,
/// relative paths resolved against `exists_dir`, as the walk answers it for
/// an element whose condition resolves there. Exposed so
/// `tests/all/condition_diff.rs` can hold `Exists()` to MSBuild over generated
/// trees of files, directories and symlinks.
pub fn evaluate_with_exists(
    condition: &str,
    props: &PropertyMap,
    exists_dir: &std::path::Path,
) -> Outcome {
    let observer = crate::observed::Observer::new().started_in(exists_dir);
    let exists = |path: &str| crate::evaluator::condition_exists(&observer, path, exists_dir);
    let probes = crate::condition::Probes {
        exists: &exists,
        observer: &observer,
    };
    crate::condition::evaluate_with_exists(condition, props, probes).outcome
}

pub use crate::evaluator::executor::{ExecutedItem, ExecutionProbe, ExecutionRead};
pub use crate::evaluator::reads::{
    EvaluationReads, InexactUnset, ItemRead, ItemRow, PropertyRead, ReadProbe, TargetDefinition,
    TargetRead,
};

/// [`crate::parse_fsproj_with_imports`], also reading `probe`'s properties and
/// item types at the end of the walk, as a target that runs on the evaluation
/// would read them. The restore-cone census reports these reads against
/// MSBuild's (stage A₁.3a of `docs/nuget-dgspec-boundary-plan.md`).
///
/// `startup_directory` is the working directory of the build process the
/// evaluation models, which MSBuild exposes as `MSBuildStartupDirectory`: the
/// directory the restore cone's `dotnet` starts in. `None` models a build
/// nobody launched, as the public entry points do, and leaves the name unset.
#[allow(clippy::too_many_arguments)]
pub fn parse_fsproj_reads(
    project: &crate::ProjectFile,
    extra_properties: &std::collections::HashMap<String, String>,
    environment: &std::collections::HashMap<String, String>,
    sdk_resolver: Option<&crate::SdkResolver<'_>>,
    glob_resolver: Option<&crate::GlobResolver<'_>>,
    startup_directory: Option<&std::path::Path>,
    probe: &ReadProbe,
) -> Result<(crate::ParsedProject, EvaluationReads), crate::ParseError> {
    let walked = crate::parse_fsproj_probed(
        project,
        extra_properties,
        environment,
        sdk_resolver,
        glob_resolver,
        startup_directory,
        Some(probe),
    )?;
    let reads = walked.reads.expect("a probed walk answers its probe");
    Ok((walked.project, reads))
}

/// Make `version_dir` (`{dotnet_root}/sdk/{version}`) an SDK the .NET host
/// counts as installed and a build starts from: the directory, the
/// `dotnet.dll` hostfxr requires in it before it will run or select it (see
/// the SDK resolver's `host_sdk_versions`), and the `MSBuild.dll` an
/// out-of-process build starts from, each a regular file of the directory's
/// own (`runs_its_own_files`). Every fake dotnet root in the test suites lays
/// its SDK version directories out through this, so a test that builds one
/// models an install hostfxr would see.
pub fn install_host_sdk_dir(version_dir: &std::path::Path) {
    std::fs::create_dir_all(version_dir).expect("create the SDK version directory");
    for entry_assembly in ["dotnet.dll", "MSBuild.dll"] {
        std::fs::write(version_dir.join(entry_assembly), "")
            .expect("write the SDK's entry assembly");
    }
}

/// [`install_host_sdk_dir`] for the SDK version directory holding `sdk_root`,
/// a `{dotnet_root}/sdk/{version}/Sdks/{name}/Sdk` directory.
pub fn install_host_sdk_of(sdk_root: &std::path::Path) {
    let version_dir = sdk_root
        .ancestors()
        .nth(3)
        .filter(|dir| dir.parent().is_some_and(|sdk| sdk.ends_with("sdk")))
        .unwrap_or_else(|| {
            panic!(
                "{} is no {{dotnet_root}}/sdk/{{version}}/Sdks/{{name}}/Sdk",
                sdk_root.display()
            )
        });
    install_host_sdk_dir(version_dir);
}

/// [`crate::fsc::compiled_assembly_name`] with the SDK whose version directory
/// is `sdk`, and every workload manifest it loads, counted as graded, whether
/// or not they are on [`crate::fsc::verified_sdks`] and
/// [`crate::fsc::verified_manifests`]: the grading run grades them before it
/// writes the list.
pub fn compiled_assembly_name_grading(
    sdk: &str,
    project_path: &std::path::Path,
    parsed: &crate::ParsedProject,
    inputs: &crate::fsc::NameInputs<'_>,
) -> crate::fsc::CompiledAssemblyName {
    crate::fsc::compiled_assembly_name_graded(
        project_path,
        parsed,
        inputs,
        &|version| version == sdk,
        &|_, _| true,
    )
}

/// [`crate::fsc::inner_builds`] for a grading run of the SDK `sdk`, as
/// [`compiled_assembly_name_grading`] is for the name.
pub fn inner_builds_grading(
    sdk: &str,
    project_path: &std::path::Path,
    parsed: &crate::ParsedProject,
    inputs: &crate::fsc::NameInputs<'_>,
) -> Result<Vec<String>, crate::fsc::NameDecline> {
    crate::fsc::inner_builds_graded(
        project_path,
        parsed,
        inputs,
        &|version| version == sdk,
        &|_, _| true,
    )
}

/// What the walk reads as the text of the first element in `xml` that
/// MSBuild reads by its contents (a property, an item's or an item
/// definition's metadatum written as an element, or a `<UsingTask>`'s
/// `<Task>`), unexpanded, where it reproduces MSBuild's reading
/// (`Utilities.GetXmlNodeInnerContents`); `None` where it declines, or where
/// there is none. Held to MSBuild's by `tests/all/element_contents_diff.rs`.
pub fn element_contents(xml: &str) -> Option<String> {
    let document = crate::document::parse(xml).ok()?;
    let named = |node: &roxmltree::Node<'_, '_>, names: &[&str]| {
        node.is_element() && names.contains(&node.tag_name().name())
    };
    let element = document.root_element().descendants().find(|node| {
        let Some(parent) = node.parent_element() else {
            return false;
        };
        node.is_element()
            && (named(&parent, &["PropertyGroup"])
                || (named(node, &["Task"]) && named(&parent, &["UsingTask"]))
                || parent
                    .parent_element()
                    .is_some_and(|group| named(&group, &["ItemGroup", "ItemDefinitionGroup"])))
    })?;
    crate::evaluator::element_inner_contents(element)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use super::without_judged_rejections;

    /// A `<Link>` reading item metadata, which MSBuild evaluates
    /// (`docs\notes.txt`, #1779): the walk judges it a possible rejection,
    /// and with judged rejections switched off records none, and leaves the
    /// Compile list certain.
    #[test]
    fn a_judged_rejection_is_no_claim_under_the_switch() {
        let source = r#"<Project><ItemGroup><Compile Include="A.fs" /><None Include="notes.txt"><Link>docs\%(Filename)%(Extension)</Link></None></ItemGroup></Project>"#;
        let parse = || {
            crate::parse_fsproj(
                &crate::ProjectFile::buffer(Path::new("/repo/proj/Demo.fsproj"), source)
                    .expect("a full path"),
                &HashMap::new(),
                &HashMap::new(),
            )
            .expect("well-formed")
        };
        let judged = parse();
        assert!(
            matches!(
                judged.rejection,
                Some(crate::Rejection {
                    certainty: crate::RejectionCertainty::Possible,
                    cause: crate::RejectionCause::UnjudgedMetadata { .. },
                    ..
                })
            ),
            "{:#?}",
            judged.rejection
        );
        assert!(judged.items_uncertain);
        let unjudged = without_judged_rejections(parse);
        assert_eq!(unjudged.rejection, None);
        assert!(!unjudged.items_uncertain, "{:#?}", unjudged.diagnostics);
        assert!(
            unjudged.diagnostics.is_empty(),
            "{:#?}",
            unjudged.diagnostics
        );
        let compiled: Vec<_> = unjudged
            .items
            .iter()
            .filter_map(|item| item.include.file_name()?.to_str())
            .collect();
        assert_eq!(compiled, ["A.fs"]);
        // The switch lasts only inside its walk.
        assert_eq!(parse().rejection, judged.rejection);
    }

    /// A file MSBuild's loader refuses, and a certain import of a missing
    /// file, are claimed under the switch as without it.
    #[test]
    fn the_kept_rejections_are_claimed_under_the_switch() {
        let tmp = tempfile::TempDir::new().expect("a temporary directory");
        let dir = crate::observed::host_fs::canonicalize(tmp.path()).expect("canonical");
        for (source, import) in [
            (
                r#"<Project><ItemGroup><I Include="" /></ItemGroup></Project>"#,
                false,
            ),
            (r#"<Project><Import Project="" /></Project>"#, false),
            (
                r#"<Project><Import Project="missing.props" /></Project>"#,
                true,
            ),
        ] {
            let parse = || {
                crate::parse_fsproj_with_imports(
                    &crate::ProjectFile::buffer(&dir.join("Demo.fsproj"), source)
                        .expect("a full path"),
                    &HashMap::new(),
                    &HashMap::new(),
                    None,
                    None,
                )
                .expect("well-formed")
            };
            let judged = parse();
            assert_eq!(
                judged.rejection.as_ref().map(|r| r.certainty),
                Some(crate::RejectionCertainty::Certain),
                "{source}"
            );
            assert_eq!(
                judged
                    .rejection
                    .as_ref()
                    .map(|r| matches!(r.cause, crate::RejectionCause::Import { .. })),
                Some(import),
                "{source}: {:#?}",
                judged.rejection
            );
            assert_eq!(
                without_judged_rejections(parse).rejection,
                judged.rejection,
                "{source}"
            );
        }
    }
}
