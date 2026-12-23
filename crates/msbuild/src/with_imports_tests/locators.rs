//! Multi-root (locator-style) SDK resolution through the walker:
//! `<Import Project="P" Sdk="S"/>` where the resolver returns
//! [`SdkResolution::Roots`] imports `P` against every root in order,
//! zero roots is an exact no-op, and the `<Project Sdk="…">` shorthand
//! cannot be backed by a locator (docs/completed/sdk-chain-exactness-plan.md,
//! Stage B / D1).

use super::*;
use tempfile::TempDir;

fn roots_resolver(
    locator_name: &'static str,
    roots: Vec<PathBuf>,
) -> impl Fn(&str) -> Result<SdkResolution, SdkResolveError> {
    move |name: &str| {
        if name == locator_name {
            Ok(SdkResolution::Roots(roots.clone()))
        } else {
            Err(SdkResolveError::NotFound)
        }
    }
}

/// A multi-root resolution walks `Project` against every root, in
/// order, all sharing one property table — the second root's write to
/// the overlapping name wins, the first root's non-overlapping write
/// survives.
#[test]
fn import_sdk_with_multiple_roots_imports_each_in_order() {
    let tmp = TempDir::new().unwrap();
    let r1 = tmp.path().join("m1");
    let r2 = tmp.path().join("m2");
    write_at(
        &r1,
        "W.targets",
        r#"<Project>
  <PropertyGroup><P>one</P><Q>one</Q></PropertyGroup>
</Project>"#,
    );
    write_at(
        &r2,
        "W.targets",
        r#"<Project>
  <PropertyGroup><P>two</P></PropertyGroup>
</Project>"#,
    );
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project>
  <Import Project="W.targets" Sdk="My.Locator" />
</Project>"#,
    );
    let result = parse_file_with_sdk_resolution(
        &project_path,
        roots_resolver("My.Locator", vec![r1.clone(), r2.clone()]),
    );
    assert_eq!(result.properties.get("P").map(String::as_str), Some("two"));
    assert_eq!(result.properties.get("Q").map(String::as_str), Some("one"));
    assert!(
        result.diagnostics.is_empty(),
        "diags: {:?}",
        result.diagnostics
    );
    assert!(!result.package_references_uncertain);
}

/// Zero roots is MSBuild's empty workload-resolver result: the import
/// cleanly contributes nothing and every certainty axis is untouched.
#[test]
fn import_sdk_with_zero_roots_is_an_exact_noop() {
    let tmp = TempDir::new().unwrap();
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project>
  <Import Project="AutoImport.props" Sdk="My.Locator" />
  <ItemGroup>
    <PackageReference Include="Newtonsoft.Json" Version="13.0.3" />
  </ItemGroup>
</Project>"#,
    );
    let result =
        parse_file_with_sdk_resolution(&project_path, roots_resolver("My.Locator", Vec::new()));
    assert!(
        result.diagnostics.is_empty(),
        "diags: {:?}",
        result.diagnostics
    );
    assert!(!result.is_partial);
    assert!(!result.package_references_uncertain);
    assert_eq!(result.package_references.len(), 1);
}

/// With zero roots there is no directory for an empty `Project` to name, and
/// MSBuild accepts such an import, so the walk claims no rejection of it.
#[test]
fn import_sdk_with_zero_roots_and_an_empty_project_claims_no_rejection() {
    let tmp = TempDir::new().unwrap();
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project>
  <Import Project="$(Empty)" Sdk="My.Locator" />
</Project>"#,
    );
    let result =
        parse_file_with_sdk_resolution(&project_path, roots_resolver("My.Locator", Vec::new()));
    assert_ne!(
        result.rejection.map(|r| r.certainty),
        Some(crate::RejectionCertainty::Certain)
    );
}

/// Dependency items inside locator-resolved files are captured through
/// the ordinary machinery, and the roots count as SDK machinery for the
/// Compile-tolerance set.
#[test]
fn locator_resolved_file_contributes_dependency_items() {
    let tmp = TempDir::new().unwrap();
    let manifest = tmp.path().join("manifest");
    write_at(
        &manifest,
        "WorkloadManifest.targets",
        r#"<Project>
  <ItemGroup>
    <FrameworkReference Include="Microsoft.Fake.Workload" />
  </ItemGroup>
</Project>"#,
    );
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project>
  <Import Project="WorkloadManifest.targets" Sdk="My.Locator" />
</Project>"#,
    );
    let result = parse_file_with_sdk_resolution(
        &project_path,
        roots_resolver("My.Locator", vec![manifest.clone()]),
    );
    assert_eq!(
        result
            .framework_references
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>(),
        ["Microsoft.Fake.Workload"],
        "diags: {:?}",
        result.diagnostics
    );
    assert!(!result.package_references_uncertain);
}

/// The `<Project Sdk="…">` shorthand needs the canonical entry points a
/// locator-style resolution doesn't have — degrade, don't invent them.
#[test]
fn project_sdk_attribute_resolving_to_roots_degrades() {
    let tmp = TempDir::new().unwrap();
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project Sdk="My.Locator">
  <ItemGroup><Compile Include="A.fs" /></ItemGroup>
</Project>"#,
    );
    let result =
        parse_file_with_sdk_resolution(&project_path, roots_resolver("My.Locator", Vec::new()));
    assert!(result.is_partial);
    assert!(result.items_uncertain);
    assert!(result.package_references_uncertain);
}

/// `UnsupportedLayout` surfaces as `SdkResolutionUnsupported` and marks
/// the dependency set uncertain — the skipped import may have carried
/// dependency items.
#[test]
fn unsupported_layout_marks_package_uncertain() {
    let tmp = TempDir::new().unwrap();
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project>
  <Import Project="WorkloadManifest.targets" Sdk="My.Locator" />
</Project>"#,
    );
    let result = parse_file_with_sdk_resolution(&project_path, |name: &str| {
        if name == "My.Locator" {
            Err(SdkResolveError::UnsupportedLayout {
                reason: "workload set present".to_string(),
            })
        } else {
            Err(SdkResolveError::NotFound)
        }
    });
    assert!(
        result.diagnostics.iter().any(|d| matches!(
            &d.kind,
            DiagnosticKind::SdkResolutionUnsupported { name, .. } if name == "My.Locator"
        )),
        "diags: {:?}",
        result.diagnostics
    );
    assert!(result.package_references_uncertain);
}

/// A locator import's `Project` resolves against every root as MSBuild's
/// `Path.Combine(root, project)` does, so `..` climbs out of each root to
/// its own sibling.
#[test]
fn locator_import_project_climbs_out_of_each_root() {
    let tmp = TempDir::new().unwrap();
    let mut roots = Vec::new();
    for name in ["first", "second"] {
        let root = tmp.path().join(name).join("manifest");
        std::fs::create_dir_all(&root).unwrap();
        roots.push(root);
        write_at(
            &tmp.path().join(name).join("shared"),
            "W.targets",
            &format!(
                "<Project><PropertyGroup><Seen>$(Seen);{name}</Seen></PropertyGroup></Project>"
            ),
        );
    }
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project>
  <Import Project="..\shared/W.targets" Sdk="My.Locator" />
</Project>"#,
    );
    let result = parse_file_with_sdk_resolution(&project_path, roots_resolver("My.Locator", roots));
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_eq!(
        result.properties.get("Seen").map(String::as_str),
        Some(";first;second")
    );
}

/// A file-level symlink-merge layout (Nix's combined dotnet tree, but any
/// store-of-symlinks qualifies) makes a locator-resolved workload manifest's
/// reach path and its *canonical* path land under different roots: the merge
/// directory is real, but the `WorkloadManifest.targets` inside it is a symlink
/// back to the originating store. A canonical-only Compile-tolerance check then
/// scores this SDK-internal manifest as a user file, so its `<ImportGroup>`
/// condition on an undefined property flips `items_uncertain` and refuses the
/// project fold for every real SDK project (regression guarded end-to-end by
/// `crates/lsp/tests/all/sdk_project_fold_e2e.rs`; this reproduces it hermetically).
#[test]
#[cfg(unix)]
fn locator_manifest_symlinked_out_of_its_root_is_still_sdk_tolerated() {
    let tmp = TempDir::new().unwrap();
    // The real manifest lives in a separate "store" directory and gates a
    // `<Compile>` on an undefined property — the shape a real workload manifest
    // uses to gate platform-specific machinery.
    let store = tmp.path().join("store");
    let real_manifest = write_at(
        &store,
        "WorkloadManifest.targets",
        r#"<Project>
  <ItemGroup Condition="'$(TargetPlatformIdentifier)' == 'android'">
    <Compile Include="Android.fs" />
  </ItemGroup>
</Project>"#,
    );
    // The "merge" directory the locator points at is a real directory whose
    // `WorkloadManifest.targets` is a per-file symlink into the store — so the
    // file canonicalises out of the merge root while its own directory does not.
    let merge = tmp.path().join("merge");
    std::fs::create_dir_all(&merge).unwrap();
    std::os::unix::fs::symlink(&real_manifest, merge.join("WorkloadManifest.targets")).unwrap();

    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project>
  <Import Project="WorkloadManifest.targets" Sdk="My.Locator" />
  <ItemGroup>
    <Compile Include="A.fs" />
  </ItemGroup>
</Project>"#,
    );
    let result = parse_file_with_sdk_resolution(
        &project_path,
        roots_resolver("My.Locator", vec![merge.clone()]),
    );
    assert!(
        !result.items_uncertain,
        "a locator-resolved workload manifest reached through a symlink-merge root \
         is SDK machinery and must not flip items_uncertain; diags: {:?}",
        result.diagnostics
    );
    assert!(result.compile_condition_uncertainties.is_empty());
}

/// The workload resolver MSBuild runs looks for `global.json` from the
/// directory of the evaluated `SolutionPath` where one is set (#1016), and
/// the resolver the walk asks looks from the project's. So a workload
/// locator import declines wherever `SolutionPath` may hold a solution, and
/// is followed where it is certainly unset, empty or `*Undefined*` (a
/// document's whitespace-only value reads as empty). MSBuild
/// would resolve the declining rows by the `global.json` found from
/// `/elsewhere` (inferred from Evaluator.cs and WorkloadSdkResolver.cs, not
/// run).
#[test]
fn a_workload_locator_import_declines_where_solution_path_may_be_set() {
    const LOCATOR: &str = "Microsoft.NET.SDK.WorkloadManifestTargetsLocator";
    const IMPORT: &str = r#"<Import Project="WorkloadManifest.targets" Sdk="Microsoft.NET.SDK.WorkloadManifestTargetsLocator" />"#;
    let tmp = TempDir::new().unwrap();
    let manifest = tmp.path().join("manifest");
    write_at(
        &manifest,
        "WorkloadManifest.targets",
        "<Project><PropertyGroup><P>from-manifest</P></PropertyGroup></Project>",
    );
    let declined = |result: &ParsedProject| {
        result.diagnostics.iter().any(|d| {
            matches!(&d.kind, DiagnosticKind::SdkResolutionUnsupported { name, .. } if name == LOCATOR)
        })
    };
    let solution = |value: &str| {
        format!("<PropertyGroup><SolutionPath>{value}</SolutionPath></PropertyGroup>")
    };
    let owned = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    // (label, body before the import, globals, environment, declines)
    write_at(tmp.path(), "loads.props", "<Project/>");
    /// Name-value pairs: globals or the environment.
    type Pairs<'a> = &'a [(&'a str, &'a str)];
    let cases: [(&str, String, Pairs<'_>, Pairs<'_>, bool); 11] = [
        ("absent", String::new(), &[], &[], false),
        ("empty", solution(""), &[], &[], false),
        ("blank", solution("  "), &[], &[], false),
        ("*Undefined*", solution("*Undefined*"), &[], &[], false),
        ("a document write", solution("/elsewhere/a.sln"), &[], &[], true),
        (
            "a global",
            String::new(),
            &[("SolutionPath", "/elsewhere/a.sln")],
            &[],
            true,
        ),
        ("a blank global", String::new(), &[("SolutionPath", " ")], &[], true),
        (
            "the environment",
            String::new(),
            &[],
            &[("SolutionPath", "/elsewhere/a.sln")],
            true,
        ),
        (
            "an undecided write",
            "<PropertyGroup><SolutionPath Condition=\"'É' == 'é'\">/elsewhere/a.sln</SolutionPath></PropertyGroup>".to_string(),
            &[],
            &[],
            true,
        ),
        // Behind content the walk could not see, an unbound name is no
        // longer exactly unset, but the evaluation is uncertain already.
        (
            "an opaque walk holding no value",
            "<Import Project=\"loads.props\" Condition=\"'É' == 'é'\" />".to_string(),
            &[],
            &[],
            false,
        ),
        // A possible rejection withdraws every answer already, and reads
        // every unbound name as inexact: the import is followed as before.
        (
            "after a possible rejection",
            "<Import Project=\"$(Nothing)\" Condition=\"'É' == 'é'\" />".to_string(),
            &[],
            &[],
            false,
        ),
    ];
    for (index, (label, before, globals, environment, declines)) in cases.into_iter().enumerate() {
        let project_path = write_at(
            tmp.path(),
            &format!("Demo{index}.fsproj"),
            &format!("<Project>{before}{IMPORT}</Project>"),
        );
        let result = parse_file_with_sdk_env(
            &project_path,
            roots_resolver(LOCATOR, vec![manifest.clone()]),
            owned(globals),
            owned(environment),
        );
        assert_eq!(
            declined(&result),
            declines,
            "{label}: {:?}",
            result.diagnostics
        );
        if declines {
            assert!(
                !result.property("P").is_exact(),
                "{label}: {:?}",
                result.property("P")
            );
        } else if !matches!(
            label,
            "after a possible rejection" | "an opaque walk holding no value"
        ) {
            assert_eq!(
                result.property("P"),
                PropertyRead::Value("from-manifest".to_string()),
                "{label}: {:?}",
                result.diagnostics
            );
        }
    }
}
