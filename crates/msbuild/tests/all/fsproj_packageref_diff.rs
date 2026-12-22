//! Differential tests: the `<PackageReference>` / `<FrameworkReference>` lists
//! the walk's probe reads (`test_support::parse_fsproj_reads`) vs `dotnet
//! msbuild -getItem:PackageReference,FrameworkReference` for the same
//! project. Ground-truth validation of the lists' semantics — the
//! `Version`/`VersionOverride`/`*Assets` metadata (attribute or child
//! element), `Include="A;B"` splitting, `$(…)` expansion, and `Condition`
//! evaluation — against a real MSBuild evaluation. Each fixture's lists must
//! be exact, and are compared on identities and every metadatum a row does
//! not mark unknown.
//!
//! Scope: the always-on fixtures are bare `<Project>` files, so MSBuild
//! injects no implicit packages (e.g. FSharp.Core) and both sides see exactly
//! the project's own references; the `sdk_style_*` fixtures walk the real
//! SDK. `Update` items are diffed here: MSBuild's item view collapses Include
//! and matching `Update` (a prior `Include`'s metadata is overwritten per key
//! by each following `Update`, and a lone `Update` matching no prior
//! `Include` is dropped), and the probe's rows hold the effective list.
//!
//! Each fixture spawns `dotnet msbuild`, so these run under `nix develop`
//! (offline SDK) like the sibling `fsproj_msbuild_diff` tests.

use borzoi_msbuild::observed::host_fs;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::common;

use crate::common::{assert_rows_match, parse_package_lists};
use borzoi_msbuild::test_support::EvaluationReads;
use borzoi_msbuild::{resolve_sdk, workloads};
use borzoi_oracle_harness::BoundedCommand;
use serde::Deserialize;

/// One MSBuild item as `-getItem` serialises it: `Identity` plus whatever
/// metadata is set (only present keys appear).
#[derive(Deserialize)]
struct MsbuildItem {
    #[serde(rename = "Identity")]
    identity: String,
    #[serde(flatten)]
    metadata: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Items {
    #[serde(rename = "PackageReference", default)]
    package_reference: Vec<MsbuildItem>,
    #[serde(rename = "PackageVersion", default)]
    package_version: Vec<MsbuildItem>,
    #[serde(rename = "GlobalPackageReference", default)]
    global_package_reference: Vec<MsbuildItem>,
    #[serde(rename = "FrameworkReference", default)]
    framework_reference: Vec<MsbuildItem>,
}

#[derive(Deserialize)]
struct GetItemOutput {
    #[serde(rename = "Items")]
    items: Items,
}

/// The package metadata these fixtures write and compare.
const PKG_METADATA: [&str; 5] = [
    "Version",
    "VersionOverride",
    "IncludeAssets",
    "ExcludeAssets",
    "PrivateAssets",
];

/// MSBuild's items, as [`assert_rows_match`] takes them.
fn theirs(items: &[MsbuildItem]) -> Vec<(String, std::collections::HashMap<String, String>)> {
    items
        .iter()
        .map(|item| {
            (
                item.identity.clone(),
                item.metadata
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            )
        })
        .collect()
}

/// The PackageReference and FrameworkReference lists of `reads` are exact and
/// MSBuild's.
fn assert_dependency_lists_match(reads: &EvaluationReads, msbuild: &GetItemOutput, xml: &str) {
    for item_type in ["PackageReference", "FrameworkReference"] {
        assert!(
            reads.items[item_type].exact,
            "the {item_type} list is not exact: {:?}\n{xml}",
            reads.items[item_type]
        );
    }
    assert_rows_match(
        &reads.items["PackageReference"],
        &theirs(&msbuild.items.package_reference),
        &PKG_METADATA,
        &format!("PackageReference of\n{xml}"),
    );
    assert_rows_match(
        &reads.items["FrameworkReference"],
        &theirs(&msbuild.items.framework_reference),
        &[],
        &format!("FrameworkReference of\n{xml}"),
    );
}

/// Budget for one `dotnet msbuild` evaluation. A cold one restores packages and
/// walks the whole SDK import chain, which is legitimately minutes, so the bound
/// is far above the harness's per-request default: it is there to stop an
/// evaluation that has *stalled* — blocked on a NuGet lock held by a concurrent
/// run in a sibling worktree, say — from hanging the suite forever, not to police
/// a slow one.
const MSBUILD_TIMEOUT: Duration = Duration::from_secs(1800);

fn run_get_item(proj: &Path, extras: &[(&str, &str)]) -> GetItemOutput {
    run_get_item_set(proj, extras, "PackageReference,FrameworkReference")
}

fn run_get_item_set(proj: &Path, extras: &[(&str, &str)], item_set: &str) -> GetItemOutput {
    let mut cmd = Command::new("dotnet");
    cmd.current_dir(env!("CARGO_MANIFEST_DIR"));
    // Same environment-stripping rationale as fsproj_msbuild_diff::run_msbuild:
    // every inherited env var is an MSBuild initial property, so a stray
    // `Configuration=…` etc. would flip which items evaluate. Keep only what
    // dotnet needs to find its runtime and packages.
    cmd.env_clear();
    for var in ["PATH", "HOME", "TMPDIR"] {
        if let Ok(value) = std::env::var(var) {
            cmd.env(var, value);
        }
    }
    for (key, value) in std::env::vars() {
        if key.starts_with("DOTNET_") || key.starts_with("NUGET_") {
            cmd.env(key, value);
        }
    }
    cmd.args(["msbuild", "-nologo"]);
    cmd.arg(format!("-getItem:{item_set}"));
    for (k, v) in extras {
        cmd.arg(format!("-p:{k}={v}"));
    }
    cmd.arg(proj);
    let out = BoundedCommand::new(cmd)
        .timeout(MSBUILD_TIMEOUT)
        .run_ok(format_args!("dotnet msbuild for {}", proj.display()));
    let stdout = String::from_utf8(out.stdout).expect("msbuild stdout is UTF-8");
    serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("parse -getItem JSON for {}: {e}\n{stdout}", proj.display()))
}

/// Write `xml` to a temp `.proj`, evaluate it both ways, assert the
/// package/framework-reference sets agree field-for-field.
fn assert_captures_match(xml: &str, extras: &[(&str, &str)]) {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let proj = dir.path().join("Diff.proj");
    std::fs::write(&proj, xml).expect("write project");

    let props = extras
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    let (_, reads) = parse_package_lists(
        &borzoi_msbuild::ProjectFile::buffer(&proj, xml)
            .expect("a project path spelt as its full path"),
        &props,
        &common::oracle_environment(),
        None,
        None,
    )
    .unwrap_or_else(|e| panic!("our parse: {e}"));
    let msbuild = run_get_item(&proj, extras);
    assert_dependency_lists_match(&reads, &msbuild, xml);
}

/// Same differential check as `assert_captures_match`, but for CPM item types,
/// whose rows are compared whether or not the list is exact.
fn assert_cpm_items_match(xml: &str, extras: &[(&str, &str)]) {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let proj = dir.path().join("Diff.proj");
    std::fs::write(&proj, xml).expect("write project");

    let props = extras
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    let (_, reads) = parse_package_lists(
        &borzoi_msbuild::ProjectFile::buffer(&proj, xml)
            .expect("a project path spelt as its full path"),
        &props,
        &common::oracle_environment(),
        None,
        None,
    )
    .unwrap_or_else(|e| panic!("our parse: {e}"));

    let msbuild = run_get_item_set(&proj, extras, "PackageVersion,GlobalPackageReference");
    assert_rows_match(
        &reads.items["PackageVersion"],
        &theirs(&msbuild.items.package_version),
        &["Version"],
        &format!("PackageVersion of\n{xml}"),
    );
    assert_rows_match(
        &reads.items["GlobalPackageReference"],
        &theirs(&msbuild.items.global_package_reference),
        &PKG_METADATA,
        &format!("GlobalPackageReference of\n{xml}"),
    );
}

/// SDK-style F# projects need a real SDK resolver on our side and a `.fsproj`
/// extension on both sides so the F# SDK targets import; their package and
/// framework lists must be exact and MSBuild's.
fn assert_sdk_captures_match(xml: &str, extras: &[(&str, &str)]) {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let proj = dir.path().join("Diff.fsproj");
    std::fs::write(&proj, xml).expect("write project");

    let props = extras
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    let dotnet_root = common::dotnet_root_from_env();
    let (user_dotnet_root, overrides_present) = common::workload_env_from_process();
    let workload_env = workloads::WorkloadEnvironment {
        user_dotnet_root: user_dotnet_root.as_deref(),
        overrides_present,
        // The fixture tempdir has no global.json above it.
        global_json: Default::default(),
        process_architecture: None,
    };
    let resolver = |name: &str, observer: &borzoi_msbuild::observed::Observer| {
        resolve_sdk(
            &dotnet_root,
            None,
            name,
            None,
            None,
            &workload_env,
            observer,
        )
    };
    let (_, reads) = parse_package_lists(
        &borzoi_msbuild::ProjectFile::buffer(&proj, xml)
            .expect("a project path spelt as its full path"),
        &props,
        &common::oracle_environment(),
        Some(&resolver),
        None,
    )
    .unwrap_or_else(|e| panic!("our parse: {e}"));
    let msbuild = run_get_item(&proj, extras);
    assert_dependency_lists_match(&reads, &msbuild, xml);
}

#[test]
fn sdk_style_netcoreapp_fsharp_implicit_dependencies_match_msbuild() {
    assert_sdk_captures_match(
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
  </PropertyGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn sdk_style_web_net10_fsharp_implicit_dependencies_match_msbuild() {
    assert_sdk_captures_match(
        r#"<Project Sdk="Microsoft.NET.Sdk.Web">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
  </PropertyGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn sdk_style_worker_net10_fsharp_implicit_dependencies_match_msbuild() {
    assert_sdk_captures_match(
        r#"<Project Sdk="Microsoft.NET.Sdk.Worker">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
  </PropertyGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn sdk_style_netstandard20_fsharp_implicit_dependencies_match_msbuild() {
    assert_sdk_captures_match(
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>netstandard2.0</TargetFramework>
  </PropertyGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn sdk_style_netstandard21_fsharp_implicit_dependencies_match_msbuild() {
    assert_sdk_captures_match(
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>netstandard2.1</TargetFramework>
  </PropertyGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn sdk_style_disable_implicit_framework_references_matches_msbuild() {
    assert_sdk_captures_match(
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <DisableImplicitFrameworkReferences>true</DisableImplicitFrameworkReferences>
  </PropertyGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn sdk_style_disable_implicit_fsharp_core_reference_matches_msbuild() {
    assert_sdk_captures_match(
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <DisableImplicitFSharpCoreReference>true</DisableImplicitFSharpCoreReference>
  </PropertyGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn version_attribute_and_metadata() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="Newtonsoft.Json" Version="13.0.1" PrivateAssets="all" />
    <PackageReference Include="Serilog" Version="3.1.1" ExcludeAssets="runtime" IncludeAssets="compile" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn case_variant_metadata_attributes_use_last_write() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="X" version="2.0" Version="1.0" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn version_child_element() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="Serilog">
      <Version>3.1.1</Version>
      <PrivateAssets>all</PrivateAssets>
    </PackageReference>
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn semicolon_split_shares_metadata() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="A;B;C" Version="1.2.3" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn property_expansion_in_id_and_version() {
    assert_captures_match(
        r#"<Project>
  <PropertyGroup>
    <PkgId>Some.Package</PkgId>
    <PkgVer>4.5.6</PkgVer>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include="$(PkgId)" Version="$(PkgVer)" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn condition_included_and_excluded() {
    let xml = r#"<Project>
  <ItemGroup>
    <PackageReference Include="Always" Version="1.0" />
    <PackageReference Include="DebugOnly" Version="2.0"
                      Condition="'$(Configuration)' == 'Debug'" />
  </ItemGroup>
</Project>"#;
    assert_captures_match(xml, &[("Configuration", "Release")]);
    assert_captures_match(xml, &[("Configuration", "Debug")]);
}

#[test]
fn version_override_metadata() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="X" Version="1.0" VersionOverride="2.0" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn package_reference_from_item_list_transfers_metadata() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <MIBCPackage Include="Alpha" Version="1.0" PrivateAssets="all" />
    <MIBCPackage Include="Beta">
      <Version>2.0</Version>
      <IncludeAssets>compile</IncludeAssets>
    </MIBCPackage>
  </ItemGroup>
  <ItemGroup>
    <PackageReference Include="Before;@(MIBCPackage);After" Version="9.0" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn package_reference_from_item_list_ignores_unmodeled_helper_metadata_uncertainty() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <MIBCPackage Include="Alpha" Version="1.0" Foo="$(Missing)" />
    <MIBCPackage Include="Beta">
      <Version>2.0</Version>
      <PrivateAssets>all</PrivateAssets>
      <Foo Condition="'$(Missing)' == 'true'">ignored</Foo>
    </MIBCPackage>
  </ItemGroup>
  <ItemGroup>
    <PackageReference Include="@(MIBCPackage)" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn package_reference_from_item_list_overrides_helper_metadata_uncertainty() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <MIBCPackage Include="Alpha" Version="$(Missing)" />
  </ItemGroup>
  <ItemGroup>
    <PackageReference Include="@(MIBCPackage)" Version="1.0" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn framework_reference_from_item_list_ignores_helper_package_metadata_uncertainty() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <SharedFramework Include="Microsoft.AspNetCore.App" Version="$(Missing)" />
  </ItemGroup>
  <ItemGroup>
    <FrameworkReference Include="@(SharedFramework)" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn package_reference_from_item_list_after_helper_remove() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <MIBCPackage Include="Alpha" Version="1.0" />
    <MIBCPackage Include="Beta" Version="2.0" />
    <MIBCPackage Remove="alpha" />
  </ItemGroup>
  <ItemGroup>
    <PackageReference Include="@(MIBCPackage)" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn package_reference_from_item_list_after_removing_bad_helper_metadata() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <MIBCPackage Include="Alpha" Version="$(Missing)" />
    <MIBCPackage Remove="Alpha" />
    <MIBCPackage Include="Beta" Version="2.0" />
  </ItemGroup>
  <ItemGroup>
    <PackageReference Include="@(MIBCPackage)" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn cpm_items_from_literals_and_item_lists_match_msbuild() {
    assert_cpm_items_match(
        r#"<Project>
  <ItemGroup>
    <CentralVersion Include="Newtonsoft.Json" Version="13.0.1" />
    <GlobalAnalyzer Include="Some.Analyzer" Version="1.0" PrivateAssets="all" />
  </ItemGroup>
  <ItemGroup>
    <PackageVersion Include="@(CentralVersion);Serilog" Version="3.1.1" />
    <GlobalPackageReference Include="@(GlobalAnalyzer)" IncludeAssets="compile" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn framework_reference_alongside_package() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="Newtonsoft.Json" Version="13.0.1" />
    <FrameworkReference Include="Microsoft.AspNetCore.App" />
    <FrameworkReference Include="Microsoft.WindowsDesktop.App" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn exclude_removes_matching_id() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="A;B;C" Exclude="B" Version="1.0" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn conditioned_metadata_child_matches_msbuild() {
    let xml = r#"<Project>
  <ItemGroup>
    <PackageReference Include="X">
      <Version Condition="'$(Chan)' == 'stable'">1.0.0</Version>
      <Version Condition="'$(Chan)' != 'stable'">2.0.0-pre</Version>
    </PackageReference>
  </ItemGroup>
</Project>"#;
    assert_captures_match(xml, &[("Chan", "stable")]);
    assert_captures_match(xml, &[("Chan", "beta")]);
}

#[test]
fn child_metadata_overrides_attribute() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="X" Version="1.0"><Version>2.0</Version></PackageReference>
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn exclude_matches_case_insensitively() {
    // MSBuild item identity is OrdinalIgnoreCase, so `Exclude="beta"` removes
    // `Beta`. Getting this wrong would over-resolve Beta (the cardinal sin).
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="Alpha;Beta" Exclude="beta" Version="1.0" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

// ---------------------------------------------------------------------------
// `PackageReference Update` merge: MSBuild folds each `Update` onto every
// *prior* `Include` of the same (case-insensitive) id, overwriting each
// specified metadatum, and drops a lone `Update` matching no prior `Include`.
// These fixtures diff the effective (collapsed) set directly against MSBuild.
// ---------------------------------------------------------------------------

#[test]
fn update_after_include_merges_metadata() {
    // Version overwritten; Include-only IncludeAssets kept; Update-only
    // PrivateAssets added. Orphan `Update="Beta"` (no prior Include) dropped.
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="Alpha" Version="1.0" IncludeAssets="all" />
    <PackageReference Update="Alpha" Version="2.0" PrivateAssets="compile" />
    <PackageReference Update="Beta" Version="9.9" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn update_before_include_does_not_apply() {
    // An `Update` preceding its `Include` modifies nothing: Gamma keeps
    // Version 1.0 and gains no PrivateAssets. Applying it would over-resolve.
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Update="Gamma" Version="7.7" PrivateAssets="all" />
    <PackageReference Include="Gamma" Version="1.0" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn multiple_updates_last_write_wins_per_key_case_insensitively() {
    // Cross-ItemGroup, case-insensitive id: later `Version` wins, the first
    // Update's PrivateAssets survives (not re-specified later).
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="Alpha" Version="1.0" />
  </ItemGroup>
  <ItemGroup>
    <PackageReference Update="ALPHA" PrivateAssets="all" />
    <PackageReference Update="alpha" Version="3.0" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn update_applies_to_all_prior_includes_of_id() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="Dup" Version="1.0" />
    <PackageReference Include="Dup" Version="1.5" />
    <PackageReference Update="Dup" PrivateAssets="all" />
  </ItemGroup>
</Project>"#,
        &[],
    );
}

// ---------------------------------------------------------------------------
// Pass-ordering pins: MSBuild finalises every property before evaluating any
// item, so an item's Include / Condition / metadata may consume a property
// written *after* its own document position. These fixtures diff that
// behaviour directly against `dotnet msbuild`.
// ---------------------------------------------------------------------------

#[test]
fn item_condition_uses_final_property_value_not_document_position_value() {
    // Flag reads "true" at the ItemGroup's position but finishes "false":
    // MSBuild excludes the package. Including it would be an over-resolve.
    assert_captures_match(
        r#"<Project>
  <PropertyGroup>
    <Flag>true</Flag>
  </PropertyGroup>
  <ItemGroup Condition="'$(Flag)' == 'true'">
    <PackageReference Include="A" Version="1.0.0" />
  </ItemGroup>
  <PropertyGroup>
    <Flag>false</Flag>
  </PropertyGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn package_version_metadata_uses_property_defined_later_in_document() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="B" Version="$(BVer)" />
  </ItemGroup>
  <PropertyGroup>
    <BVer>2.1.0</BVer>
  </PropertyGroup>
</Project>"#,
        &[],
    );
}

#[test]
fn package_gated_on_property_defined_later_in_document_is_included() {
    assert_captures_match(
        r#"<Project>
  <ItemGroup>
    <PackageReference Include="C" Version="3.0.0"
                      Condition="'$(UseC)' == 'true'" />
  </ItemGroup>
  <PropertyGroup>
    <UseC>true</UseC>
  </PropertyGroup>
</Project>"#,
        &[],
    );
}

// ---------------------------------------------------------------------------
// Real NuGet.props chain: SDK-style fixtures with a Directory.Packages.props
// up-tree, diffed against `dotnet msbuild`. Unlike the `sdk_style_*` fixtures
// above these do NOT require the full SDK dependency model to be exact — they
// compare the captured CPM item data and targeted probe properties, both of
// which must already be exact for the central-package chain
// (Sdk.props → Microsoft.Common.props → NuGet.props → Directory.Packages.props)
// to count as genuinely evaluated.
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct GetItemsAndPropertiesOutput {
    #[serde(rename = "Items")]
    items: Items,
    #[serde(rename = "Properties")]
    properties: BTreeMap<String, String>,
}

fn run_get_items_and_properties(
    proj: &Path,
    item_set: &str,
    properties: &[&str],
) -> GetItemsAndPropertiesOutput {
    let mut cmd = Command::new("dotnet");
    cmd.current_dir(env!("CARGO_MANIFEST_DIR"));
    cmd.env_clear();
    for var in ["PATH", "HOME", "TMPDIR"] {
        if let Ok(value) = std::env::var(var) {
            cmd.env(var, value);
        }
    }
    for (key, value) in std::env::vars() {
        if key.starts_with("DOTNET_") || key.starts_with("NUGET_") {
            cmd.env(key, value);
        }
    }
    cmd.args(["msbuild", "-nologo"]);
    cmd.arg(format!("-getItem:{item_set}"));
    cmd.arg(format!("-getProperty:{}", properties.join(",")));
    cmd.arg(proj);
    let out = BoundedCommand::new(cmd)
        .timeout(MSBUILD_TIMEOUT)
        .run_ok(format_args!("dotnet msbuild for {}", proj.display()));
    let stdout = String::from_utf8(out.stdout).expect("msbuild stdout is UTF-8");
    serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "parse -getItem/-getProperty JSON for {}: {e}\n{stdout}",
            proj.display()
        )
    })
}

/// Build `<canonical tempdir>/Directory.Packages.props` + `src/Diff.fsproj`,
/// parse ours with the real SDK resolver, and hand back both sides, with the
/// walk's probe of the package lists.
/// The tempdir is canonicalised up front so tempdir-rooted path property
/// values compare byte-for-byte between the two sides.
fn eval_cpm_fixture_both_ways(
    packages_props_xml: &str,
    project_xml: &str,
    item_set: &str,
    properties: &[&str],
) -> (
    borzoi_msbuild::ParsedProject,
    EvaluationReads,
    GetItemsAndPropertiesOutput,
    tempfile::TempDir,
) {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let root = host_fs::canonicalize(dir.path()).expect("canonicalize tempdir");
    std::fs::write(root.join("Directory.Packages.props"), packages_props_xml)
        .expect("write packages props");
    std::fs::create_dir_all(root.join("src")).expect("mkdir src");
    let proj = root.join("src/Diff.fsproj");
    std::fs::write(&proj, project_xml).expect("write project");

    let dotnet_root = common::dotnet_root_from_env();
    let (user_dotnet_root, overrides_present) = common::workload_env_from_process();
    let workload_env = workloads::WorkloadEnvironment {
        user_dotnet_root: user_dotnet_root.as_deref(),
        overrides_present,
        // The fixture tempdir has no global.json above it.
        global_json: Default::default(),
        process_architecture: None,
    };
    let resolver = |name: &str, observer: &borzoi_msbuild::observed::Observer| {
        resolve_sdk(
            &dotnet_root,
            None,
            name,
            None,
            None,
            &workload_env,
            observer,
        )
    };
    let (parsed, reads) = parse_package_lists(
        &borzoi_msbuild::ProjectFile::buffer(&proj, project_xml)
            .expect("a project path spelt as its full path"),
        &std::collections::HashMap::new(),
        &common::oracle_environment(),
        Some(&resolver),
        None,
    )
    .unwrap_or_else(|e| panic!("our parse: {e}"));

    let msbuild = run_get_items_and_properties(&proj, item_set, properties);
    (parsed, reads, msbuild, dir)
}

#[test]
fn sdk_style_cpm_central_versions_flow_through_real_nuget_props_chain() {
    let (_, reads, msbuild, _dir) = eval_cpm_fixture_both_ways(
        r#"<Project>
  <PropertyGroup>
    <ManagePackageVersionsCentrally>true</ManagePackageVersionsCentrally>
  </PropertyGroup>
  <ItemGroup>
    <PackageVersion Include="Newtonsoft.Json" Version="13.0.1" />
    <PackageVersion Include="FSharp.Core" Version="8.0.400" />
  </ItemGroup>
</Project>"#,
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include="Newtonsoft.Json" />
  </ItemGroup>
</Project>"#,
        "PackageVersion",
        &["CentralPackageVersionsFileImported"],
    );

    assert_rows_match(
        &reads.items["PackageVersion"],
        &theirs(&msbuild.items.package_version),
        &["Version"],
        "PackageVersion",
    );
    assert_eq!(
        msbuild
            .properties
            .get("CentralPackageVersionsFileImported")
            .map(String::as_str),
        Some("true"),
        "oracle sanity: MSBuild itself must have imported the central file"
    );
    // The explicit reference is in the list. Central-version application is
    // not asserted: MSBuild's evaluated items carry no version for it, which
    // NuGet resolves in a later target.
    assert!(
        reads.items["PackageReference"]
            .items
            .iter()
            .flatten()
            .any(|row| row.identity == "Newtonsoft.Json"),
        "explicit reference read: {:?}",
        reads.items["PackageReference"]
    );
}

#[test]
fn sdk_style_cpm_probe_properties_match_msbuild() {
    // Pins the toolset-property seeding and both property functions
    // against ground truth. Probes are written by the project body (so
    // they land in `ParsedProject::properties`) and read back from
    // MSBuild via `-getProperty`. SDK-rooted paths are compared
    // canonicalised (the resolver and MSBuild may name the same file
    // through different symlink prefixes); tempdir-rooted and scalar
    // probes compare byte-for-byte.
    let (parsed, _, msbuild, _dir) = eval_cpm_fixture_both_ways(
        r#"<Project>
  <ItemGroup>
    <PackageVersion Include="Newtonsoft.Json" Version="13.0.1" />
  </ItemGroup>
</Project>"#,
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
    <ProbeToolsVersion>$(MSBuildToolsVersion)</ProbeToolsVersion>
    <ProbeRuntimeType>$(MSBuildRuntimeType)</ProbeRuntimeType>
    <ProbeExtensionsPath>$(MSBuildExtensionsPath)</ProbeExtensionsPath>
    <ProbeNuGetPropsFile>$(NuGetPropsFile)</ProbeNuGetPropsFile>
    <ProbeCentralPath>$(DirectoryPackagesPropsPath)</ProbeCentralPath>
    <ProbeMarker>$(CentralPackageVersionsFileImported)</ProbeMarker>
    <ProbeDirAbove>$([MSBuild]::GetDirectoryNameOfFileAbove('$(MSBuildProjectDirectory)', 'Directory.Packages.props'))</ProbeDirAbove>
    <ProbeNormalize>$([MSBuild]::NormalizePath('$(MSBuildProjectDirectory)', 'nested', '..', 'probe.txt'))</ProbeNormalize>
  </PropertyGroup>
</Project>"#,
        "PackageVersion",
        &[
            "ProbeToolsVersion",
            "ProbeRuntimeType",
            "ProbeExtensionsPath",
            "ProbeNuGetPropsFile",
            "ProbeCentralPath",
            "ProbeMarker",
            "ProbeDirAbove",
            "ProbeNormalize",
        ],
    );

    let ours = |name: &str| {
        parsed
            .properties
            .get(name)
            .unwrap_or_else(|| panic!("our side did not record {name}"))
            .as_str()
    };
    let theirs = |name: &str| {
        msbuild
            .properties
            .get(name)
            .unwrap_or_else(|| panic!("msbuild did not report {name}"))
            .as_str()
    };

    // Scalar and tempdir-rooted probes: byte-for-byte.
    for name in [
        "ProbeToolsVersion",
        "ProbeRuntimeType",
        "ProbeCentralPath",
        "ProbeMarker",
        "ProbeDirAbove",
        "ProbeNormalize",
    ] {
        assert_eq!(ours(name), theirs(name), "probe {name} diverges");
    }

    // SDK-rooted path: same file, possibly via different symlink prefixes.
    // MSBuild on unix also lazily converts backslashes in path-shaped
    // property values while this walker stores values verbatim and
    // normalises at use sites — so compare file identity, not string form.
    let name = "ProbeNuGetPropsFile";
    let a = host_fs::canonicalize(ours(name).replace('\\', "/"))
        .unwrap_or_else(|e| panic!("canonicalize ours {name}={}: {e}", ours(name)));
    let b = host_fs::canonicalize(theirs(name))
        .unwrap_or_else(|e| panic!("canonicalize theirs {name}={}: {e}", theirs(name)));
    assert_eq!(a, b, "probe {name} names different files");
    // MSBuildExtensionsPath is a directory and carries a trailing
    // separator on both sides.
    assert!(
        ours("ProbeExtensionsPath").ends_with('/'),
        "ours: {}",
        ours("ProbeExtensionsPath")
    );
    assert!(
        theirs("ProbeExtensionsPath").ends_with('/'),
        "theirs: {}",
        theirs("ProbeExtensionsPath")
    );
    let a = host_fs::canonicalize(ours("ProbeExtensionsPath")).expect("ours extensions path");
    let b = host_fs::canonicalize(theirs("ProbeExtensionsPath")).expect("theirs extensions path");
    assert_eq!(a, b, "ProbeExtensionsPath names different directories");
}

#[test]
fn sdk_style_cpm_version_override_matches_msbuild() {
    let (_, reads, msbuild, _dir) = eval_cpm_fixture_both_ways(
        r#"<Project>
  <PropertyGroup>
    <ManagePackageVersionsCentrally>true</ManagePackageVersionsCentrally>
  </PropertyGroup>
  <ItemGroup>
    <PackageVersion Include="Newtonsoft.Json" Version="13.0.1" />
    <PackageVersion Include="Serilog" Version="3.1.1" />
  </ItemGroup>
</Project>"#,
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include="Newtonsoft.Json" />
    <PackageReference Include="Serilog" VersionOverride="2.0.0" />
  </ItemGroup>
</Project>"#,
        "PackageVersion,PackageReference",
        &["CentralPackageVersionsFileImported"],
    );

    assert_rows_match(
        &reads.items["PackageVersion"],
        &theirs(&msbuild.items.package_version),
        &["Version"],
        "PackageVersion",
    );
    // `VersionOverride` reads as MSBuild's evaluated item view holds it
    // (Serilog carries it, Newtonsoft does not), and is known on both rows, so
    // both are compared.
    for row in reads.items["PackageReference"].items.iter().flatten() {
        if ["Newtonsoft.Json", "Serilog"].contains(&row.identity.as_str()) {
            assert!(
                !row.uncertain_metadata
                    .contains(&"versionoverride".to_owned())
                    && row.metadata_complete,
                "{row:?}"
            );
        }
    }
    assert_rows_match(
        &reads.items["PackageReference"],
        &theirs(&msbuild.items.package_reference),
        &["VersionOverride"],
        "PackageReference",
    );
}

#[test]
fn sdk_style_cpm_global_package_reference_capture_matches_msbuild() {
    // GlobalPackageReference blocks inline version application (that
    // envelope is deliberately conservative), but the *capture* of the
    // central file's items must still match MSBuild exactly.
    let (_, reads, msbuild, _dir) = eval_cpm_fixture_both_ways(
        r#"<Project>
  <PropertyGroup>
    <ManagePackageVersionsCentrally>true</ManagePackageVersionsCentrally>
  </PropertyGroup>
  <ItemGroup>
    <PackageVersion Include="Newtonsoft.Json" Version="13.0.1" />
    <GlobalPackageReference Include="MinVer" Version="4.3.0" />
  </ItemGroup>
</Project>"#,
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include="Newtonsoft.Json" />
  </ItemGroup>
</Project>"#,
        "PackageVersion,GlobalPackageReference",
        &["CentralPackageVersionsFileImported"],
    );

    // `NuGet.targets` converts `GlobalPackageReference` items into
    // additional evaluation-time `PackageVersion` items via an
    // `Include="@(GlobalPackageReference)"` item-list reference, which
    // this walker does not model yet — so MSBuild's PackageVersion list
    // is a strict superset here. Ours must be exactly the declared items
    // and every one of them present in MSBuild's list.
    let versions = &reads.items["PackageVersion"];
    let ours_versions: Vec<(&str, Option<&str>)> = versions
        .items
        .iter()
        .flatten()
        .map(|row| {
            (
                row.identity.as_str(),
                row.metadata.get("version").map(String::as_str),
            )
        })
        .collect();
    assert_eq!(
        ours_versions,
        [("Newtonsoft.Json", Some("13.0.1"))],
        "PackageVersion capture"
    );
    for (identity, version) in &ours_versions {
        assert!(
            msbuild.items.package_version.iter().any(|item| {
                item.identity == *identity
                    && item.metadata.get("Version").map(String::as_str) == *version
            }),
            "msbuild lost a declared PackageVersion: {identity} {version:?}"
        );
    }
    assert_rows_match(
        &reads.items["GlobalPackageReference"],
        &theirs(&msbuild.items.global_package_reference),
        &PKG_METADATA,
        "GlobalPackageReference",
    );
}
