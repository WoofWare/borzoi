//! Test individual parts of MSBuild evaluation without running a build.
//! Enable the `test-support` feature to use this module.
//!
//! * Use [`evaluate`] or [`evaluate_with_exists`] to check a condition.
//!   For example, if the condition tests whether a file exists, call
//!   [`evaluate_with_exists`] with the directory to search.
//! * Use [`substitute`] to expand a property value. To check how XML changes
//!   the text before expansion, use [`element_contents`].
//! * Use [`parse_fsproj_reads`] to inspect the properties, items and targets
//!   of a project. A test can also ask which values a target would change.
//! * Use [`install_host_sdk_dir`] and [`install_runtime`] to create test
//!   directories that the SDK resolver recognises.
//!
//! When comparing with MSBuild, distinguish [`Outcome::Illegal`], where
//! MSBuild rejects a condition, from [`Outcome::Unsupported`], where Borzoi
//! can't predict the answer.

pub use crate::condition::{Decision, Eval, MAX_CONDITION_NESTING, Outcome, evaluate};
pub use crate::cost::WalkCosts;

std::thread_local! {
    static RACY_WINDOW: std::cell::Cell<Option<std::time::Duration>> =
        const { std::cell::Cell::new(None) };
}

/// Run `f` with a different threshold for treating file timestamps as
/// too recent to rely on. Use `Duration::MAX` to make every timestamp
/// suspect, or `Duration::ZERO` to accept timestamps up to the current time.
///
/// The change applies to the current thread and any reader threads Borzoi
/// starts for it. The previous threshold is restored when `f` finishes.
pub fn with_racy_window<T>(window: std::time::Duration, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<std::time::Duration>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RACY_WINDOW.set(self.0);
        }
    }
    let _restore = Restore(RACY_WINDOW.replace(Some(window)));
    f()
}

/// The window [`with_racy_window`] chose for this thread, if any.
pub(crate) fn chosen_racy_window() -> Option<std::time::Duration> {
    RACY_WINDOW.get()
}

/// Run `walk` and return its result alongside the operations counted on
/// this thread. Use the counts to test the cost of an evaluation without
/// depending on how busy the machine is.
pub fn count_walk_costs<T>(walk: impl FnOnce() -> T) -> (T, WalkCosts) {
    crate::cost::take();
    let value = walk();
    (value, crate::cost::take())
}

/// Can you determine the result without knowing the values of the
/// properties for which `uncertain` returns true? This check has no
/// access to the file system.
///
/// ```
/// use borzoi_msbuild::test_support::{Decision, PropertyMap, decide_without};
///
/// let props = PropertyMap::new();
/// let condition = "false And '$(Mode)' == 'Test'";
/// let decision = decide_without(condition, &props, &|name| name.eq_ignore_ascii_case("Mode"));
/// assert_eq!(decision, Decision::Decided(false));
/// ```
pub fn decide_without(
    condition: &str,
    props: &PropertyMap,
    uncertain: &dyn Fn(&str) -> bool,
) -> Decision {
    crate::condition::decide_without(
        condition,
        props,
        None,
        crate::condition::Site::ItemPass,
        uncertain,
    )
}
pub use crate::properties::MAX_EXPRESSION_NESTING;
/// MSBuild properties whose values depend on the current file.
pub use crate::properties::THIS_FILE_NAMES;
pub use crate::properties::escaping::{escape, unescape};

/// Does `atom` match one of the individual conditions that NuGet writes
/// on a group during restore?
pub fn nuget_group_atom(atom: &str) -> bool {
    crate::nuget_group_atom(atom)
}
pub use crate::properties::path_fixup::worlds as path_fixup_worlds;
pub use crate::properties::{Issue, PropertyMap};
pub use crate::sdk_resolver::global_json::GLOBAL_JSON_MAX_DEPTH;

/// Does `value` compare equal to `'true'` in an MSBuild condition?
/// For example, `on` and `yes` both compare equal to `true`.
pub fn is_msbuild_true(value: &str) -> bool {
    crate::evaluator::is_msbuild_true(value)
}

/// Expand a property body using `props`, then decode MSBuild escapes once.
/// The result includes any problems encountered during expansion. A
/// missing property contributes an empty string. An unsupported expression
/// stays in the text.
///
/// ```
/// use borzoi_msbuild::test_support::{PropertyMap, substitute};
///
/// let mut props = PropertyMap::new();
/// props.insert("Name", "First%20Last");
/// let (text, issues) = substitute("Hello $(Name)", &props);
/// assert_eq!(text, "Hello First Last");
/// assert!(issues.is_empty());
/// ```
pub fn substitute(input: &str, props: &PropertyMap) -> (String, Vec<Issue>) {
    let (value, issues) = crate::properties::substitute(input, props);
    (value.into_ignoring_trust().unescape(), issues)
}

/// Like [`substitute`], but allow the evaluator to consult the file
/// system, for example to search parent directories for a file.
pub fn substitute_with_fs(input: &str, props: &PropertyMap) -> (String, Vec<Issue>) {
    let observer = crate::observed::Observer::new();
    let (value, issues) = crate::properties::substitute_with_fs(input, props, &observer);
    (value.into_ignoring_trust().unescape(), issues)
}

/// Could the MSBuild toolset supply this property before evaluation starts?
/// A missing value for such a name doesn't establish that MSBuild leaves
/// it undefined. The `MSBuild` prefix alone isn't enough to tell.
pub fn is_toolset_initial_property_name(name: &str) -> bool {
    crate::evaluator::is_toolset_initial_property_name(&name.to_ascii_lowercase())
}

/// Is this property name reserved by MSBuild? Case doesn't matter.
/// Project files and environment variables can't set a reserved property.
pub fn is_msbuild_reserved_name(name: &str) -> bool {
    crate::evaluator::is_msbuild_reserved_name(name)
}

/// Reserved property names with MSBuild's spelling. Use
/// [`is_msbuild_reserved_name`] for a case-insensitive check.
pub const MSBUILD_RESERVED_NAMES: &[&str] = &crate::evaluator::MSBUILD_RESERVED_NAMES;

/// Lowercase names of properties Borzoi expects the MSBuild toolset
/// to define before evaluation starts.
pub const TOOLSET_PREDEFINED_NAMES: &[&str] = crate::evaluator::TOOLSET_PREDEFINED_NAMES;

/// List properties that expanding `raw` might read. The list can include
/// extra names, but it must include every name the expansion actually reads.
pub fn property_references(raw: &str) -> Vec<&str> {
    crate::properties::property_references(raw).collect()
}

/// The initial `VisualStudioVersion` for the SDK in `version_dir`,
/// or `None` if Borzoi leaves it unset.
pub fn toolset_visual_studio_version(version_dir: &std::path::Path) -> Option<&'static str> {
    crate::evaluator::toolset_visual_studio_version(version_dir)
}

/// The initial `MSBuildAssemblyVersion` for the SDK in `version_dir`,
/// or `None` if Borzoi leaves it unset.
pub fn toolset_assembly_version(version_dir: &std::path::Path) -> Option<&'static str> {
    crate::evaluator::toolset_assembly_version(version_dir)
}

/// Find the workload feature band of SDK `version` using the rules of
/// host SDK `host`. Returns `None` if Borzoi can't determine the band.
pub fn workload_feature_band(version: &str, host: &str) -> Option<String> {
    crate::sdk_resolver::workloads::feature_band_of(version, host)
}

/// Does the workload resolver support `version` as the host SDK version?
pub fn workload_accepts_host_version(version: &str) -> bool {
    crate::sdk_resolver::workloads::accepts_host_version(version)
}

/// Compare two SDK versions by their workload feature bands.
/// Returns `None` if Borzoi can't determine either band.
pub fn compare_workload_feature_bands(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    crate::sdk_resolver::workloads::compare_feature_bands(a, b)
}

/// Can host SDK `host` select a unique highest version from these
/// manifest directory names? Pass at least two names. An unsupported
/// comparison or a tie for the highest version gives `false`.
pub fn workload_manifest_versions_are_told_apart(names: &[&str], host: &str) -> bool {
    crate::sdk_resolver::workloads::manifest_versions_are_told_apart(names, host)
}

/// Evaluate a condition using the file system. For example,
/// `Exists('Common.props')` looks for `Common.props` in `exists_dir`.
/// This returns only the outcome. Use [`evaluate`] for a condition that
/// needs no files when you also want the names of missing properties.
pub fn evaluate_with_exists(
    condition: &str,
    props: &PropertyMap,
    exists_dir: &std::path::Path,
) -> Outcome {
    let observer = crate::observed::Observer::new();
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

/// Evaluate a project as [`crate::parse_fsproj_with_imports`] does and
/// also report the values requested by [`ReadProbe`]. A request to run
/// targets leaves the returned project and its initial values unchanged.
///
/// When comparing a build, pass the directory where the build process
/// started as `startup_directory`. This sets `MSBuildStartupDirectory`.
/// Pass `None` to leave it unset, as the ordinary parser does.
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

/// Create a test SDK directory at `{dotnet_root}/sdk/{version}`.
/// The resolver can find it, but the files can't run a build.
///
/// Use a temporary directory. This overwrites `dotnet.dll` and
/// `MSBuild.dll` with empty files.
///
/// # Panics
///
/// Panics if the directory or either file can't be created.
pub fn install_host_sdk_dir(version_dir: &std::path::Path) {
    std::fs::create_dir_all(version_dir).expect("create the SDK version directory");
    for entry_assembly in ["dotnet.dll", "MSBuild.dll"] {
        std::fs::write(version_dir.join(entry_assembly), "")
            .expect("write the SDK's entry assembly");
    }
}

/// Call [`install_host_sdk_dir`] for the SDK containing `sdk_root`.
/// Pass a path like `{dotnet_root}/sdk/{version}/Sdks/{name}/Sdk`
/// inside a test directory. This overwrites the SDK's entry assemblies.
///
/// # Panics
///
/// Panics if the expected ancestor directory is missing or the test SDK
/// can't be created.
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

/// Set the runtime version that a test SDK requests by overwriting
/// `dotnet.runtimeconfig.json` in `version_dir`.
///
/// # Panics
///
/// Panics if the configuration file can't be written.
pub fn name_sdk_runtime(version_dir: &std::path::Path, runtime: &str) {
    std::fs::write(
        version_dir.join("dotnet.runtimeconfig.json"),
        format!(
            r#"{{"runtimeOptions":{{"framework":{{"name":"Microsoft.NETCore.App","version":"{runtime}"}}}}}}"#
        ),
    )
    .expect("write the SDK's runtime configuration");
}

/// Create the directory and `.deps.json` file that let the host recognise
/// a runtime of version `runtime` for this platform. Use a temporary
/// `dotnet_root`. The files only support tests of runtime selection.
///
/// # Panics
///
/// Panics if the directory or file can't be created.
pub fn install_runtime(dotnet_root: &std::path::Path, runtime: &str) {
    let dir = dotnet_root
        .join("shared/Microsoft.NETCore.App")
        .join(runtime);
    std::fs::create_dir_all(&dir).expect("create the runtime's directory");
    let os = match (cfg!(target_os = "macos"), cfg!(target_env = "musl")) {
        (true, _) => "osx",
        (false, true) => "linux-musl",
        (false, false) => "linux",
    };
    let architecture = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    std::fs::write(
        dir.join("Microsoft.NETCore.App.deps.json"),
        format!(
            r#"{{"runtimeTarget":{{"name":".NETCoreApp,Version=v10.0/{os}-{architecture}"}}}}"#
        ),
    )
    .expect("write the runtime's deps.json");
}

/// Configure the test SDK in `{dotnet_root}/sdk/{version}` to request a
/// runtime and create that runtime under the same test root. See
/// [`name_sdk_runtime`] and [`install_runtime`] to choose versions separately.
///
/// # Panics
///
/// Panics if the path has no grandparent or the files can't be written.
pub fn give_sdk_a_runtime(version_dir: &std::path::Path) {
    const RUNTIME: &str = "10.0.5";
    name_sdk_runtime(version_dir, RUNTIME);
    let dotnet_root = version_dir
        .ancestors()
        .nth(2)
        .expect("an SDK version directory lies in a dotnet root's `sdk`");
    install_runtime(dotnet_root, RUNTIME);
}

/// Test [`crate::fsc::compiled_assembly_name`] on a candidate SDK version
/// before adding it to the verified list. This treats `sdk` and every
/// workload manifest it loads as already verified for this comparison.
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

/// Read the text of the first property, metadata element or `<UsingTask>`
/// task body in `xml`, before expanding properties. Returns `None` if the
/// document doesn't parse, no such element exists or Borzoi can't tell
/// what text MSBuild would read.
pub fn element_contents(xml: &str) -> Option<String> {
    let document = crate::document::parse(xml).ok()?;
    let named = |node: &roxmltree::Node<'_, '_>, names: &[&str]| {
        node.is_element() && names.contains(&crate::document::element_name(*node))
    };
    let element = crate::document::every_descendant(document.root_element()).find(|node| {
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
    crate::evaluator::collect_element_text(element)
}

/// List what a document outside the SDK defines, as recorded in
/// [`crate::ForeignDefinitions`]. Returns `None` if `xml` doesn't parse.
pub fn document_definitions(xml: &str) -> Option<crate::ForeignDefinitions> {
    let document = crate::document::parse(xml).ok()?;
    let mut definitions = crate::ForeignDefinitions::default();
    definitions.record_document(document.root_element(), std::path::Path::new("document"));
    Some(definitions)
}
