//! The toolset seeds' provenance rule, which is **two** rules that look like
//! one omission.
//!
//! `State::seed_toolset_properties` fills MSBuild's toolset properties once an
//! SDK resolves to the canonical dotnet layout. It handles two groups
//! differently, and the difference is deliberate even though the second reads
//! like a missing call:
//!
//! - **Reserved** (`MSBuildToolsPath`, `MSBuildBinPath`, `MSBuildToolsVersion`,
//!   `MSBuildRuntimeType`, `MSBuildAssemblyVersion`) — seeded *over* whatever the walk stored, and their
//!   provenance is scrubbed. Real MSBuild rejects a project write to these
//!   outright, so any value or taint the walk accumulated describes something
//!   no real evaluation ever sees.
//! - **Overridable** (`MSBuildSDKsPath`, `MSBuildExtensionsPath32`,
//!   `MSBuildExtensionsPath`) — seeded only into an empty slot whose trust is
//!   certain. Real MSBuild honours a project write here, so a write the walker
//!   *refused*, or made under a gate it could not decide, may really have set
//!   the property in the real build: the slot stays empty, and its reads
//!   decline (#1049). A write the walker never *saw* (behind an import it
//!   could not follow or decide) leaves no mark at all, so there the seed is
//!   withheld outright.
//!
//! Ground truth (dotnet 10.0.301, probed 2026-08-02, plain `<Project>` writing
//! each name and reading it back with `-getProperty`):
//!
//! ```text
//! <MSBuildToolsPath>/SPOOFED</…>         → error MSB4004: … reserved, and cannot be modified
//! <MSBuildSDKsPath>/SPOOFED</…>          → "/SPOOFED"
//! <MSBuildExtensionsPath32>/SPOOFED32</…> → "/SPOOFED32"
//! ```
//!
//! Without this test the asymmetry is prose, and the natural "tidy-up" —
//! giving the overridable seeds the same `apply_property_provenance(Clear)`
//! call the reserved ones get — silently converts a correct decline into a
//! wrong commit: the walker would publish its own fallback path as certain
//! while the real build used the project's value.

use crate::common;

use std::collections::HashMap;

use crate::common::parse_fsproj_with_imports;
use borzoi_msbuild::{LoadTimeError, ParsedProject, RejectionCause, resolve_sdk, workloads};
use tempfile::TempDir;

/// Parse `body` with the real SDK resolver, so `seed_toolset_properties` runs.
fn parse_with_real_sdk(body: &str) -> ParsedProject {
    let tmp = TempDir::new().unwrap();
    let project_path = tmp.path().join("Demo.fsproj");
    std::fs::write(&project_path, body).expect("write project");
    parse_at_with_real_sdk(body, &project_path)
}

/// [`parse_with_real_sdk`] for a project already written at `project_path`,
/// beside whatever files it imports.
fn parse_at_with_real_sdk(body: &str, project_path: &std::path::Path) -> ParsedProject {
    let dotnet_root = common::dotnet_root_from_env();
    let (user_dotnet_root, overrides_present) = common::workload_env_from_process();
    let resolver = |name: &str, observer: &borzoi_msbuild::observed::Observer| {
        resolve_sdk(
            &dotnet_root,
            None,
            name,
            None,
            None,
            &workloads::WorkloadEnvironment {
                user_dotnet_root: user_dotnet_root.as_deref(),
                overrides_present,
                global_json: Default::default(),
                process_architecture: None,
            },
            observer,
        )
    };
    parse_fsproj_with_imports(
        &borzoi_msbuild::ProjectFile::buffer(project_path, body)
            .expect("a project path spelt as its full path"),
        &HashMap::new(),
        &common::oracle_environment(),
        Some(&resolver as &borzoi_msbuild::SdkResolver<'_>),
        None,
    )
    .expect("well-formed XML parses")
}

/// A document whose body writes `name` under a condition the walker cannot
/// decide, *before* any SDK resolves — so the refused write lands before
/// `seed_toolset_properties` and the seed meets a name that is unset but
/// marked.
///
/// The entry deliberately has no `Sdk` attribute: with one, the SDK resolves
/// (and seeds) before the body is ever walked, and the ordering this test is
/// about cannot arise.
///
/// `'$(X)É' == '$(X)é'` is ordinary MSBuild that this crate does not
/// model (case folding outside ASCII), and MSBuild evaluates it **true**,
/// throwing on nothing — so the real build performs the write.
fn refused_write_before_the_sdk(name: &str) -> String {
    format!(
        r#"<Project>
  <PropertyGroup>
    <X>abc</X>
    <{name} Condition="'$(X)É' == '$(X)é'">/SPOOFED</{name}>
  </PropertyGroup>
  <Import Sdk="Microsoft.NET.Sdk" Project="Sdk.props" />
</Project>"#
    )
}

/// The names of the toolset a project may write.
const OVERRIDABLE: &[&str] = &[
    "MSBuildSDKsPath",
    "MSBuildExtensionsPath32",
    "MSBuildExtensionsPath",
];

/// Before any SDK resolves, a project writes a name of the toolset by a
/// condition the walk cannot decide, or by a value it refuses to compute.
/// MSBuild makes either write, so the toolset's own path is only a guess, and
/// neither the name nor anything computed from it may read as exact. The import
/// names the SDK, and so the toolset, without running any SDK file: one that
/// read the name would fail the build.
#[test]
fn an_overridable_toolset_seed_keeps_a_refused_writes_uncertainty() {
    let mut oracle = common::Oracle::spawn();
    for name in OVERRIDABLE {
        for write in [
            format!("<{name} Condition=\"'$(X)É' == '$(X)é'\">/custom</{name}>"),
            format!("<{name}>$([System.String]::Copy('/custom'))</{name}>"),
        ] {
            let tmp = TempDir::new().unwrap();
            let empty = tmp.path().join("empty.props");
            std::fs::write(&empty, "<Project />").unwrap();
            let project = tmp.path().join("Demo.fsproj");
            let body = format!(
                r#"<Project>
  <PropertyGroup><X>abc</X>{write}</PropertyGroup>
  <Import Sdk="Microsoft.NET.Sdk" Project="{}" />
  <PropertyGroup><P>$({name}.StartsWith('/custom'))</P><C>$({name})</C></PropertyGroup>
</Project>"#,
                empty.display()
            );
            std::fs::write(&project, &body).unwrap();
            let names = [name.to_string(), "P".to_string(), "C".to_string()];
            let theirs = oracle
                .project(&body, &names, Some(&project), &[])
                .expect("MSBuild evaluates the project");
            assert_eq!(theirs[*name], "/custom", "{write}");
            assert_eq!(theirs["P"], "True", "{write}");
            assert_eq!(theirs["C"], "/custom", "{write}");
            let parsed = parse_at_with_real_sdk(&body, &project);
            for read in &names {
                let ours = parsed.property(read);
                assert!(!ours.is_exact(), "{write}: {read} reads {ours:?}");
            }
            // A doubted read passes the above whatever the slot holds, so the
            // raw table is held too: `C`, the project's copy of the name, does
            // not hold the toolset's seed, the name's value in the same project
            // without the write.
            let unwritten = body.replace(write.as_str(), "");
            let seed = match parse_at_with_real_sdk(&unwritten, &project).property(name) {
                borzoi_msbuild::PropertyRead::Value(seed) => seed,
                other => panic!("{name}: the toolset seeds an unwritten name: {other:?}"),
            };
            assert_ne!(
                parsed.properties.get("C"),
                Some(&seed),
                "{write}: C copies the toolset's seed"
            );
        }
    }
}

#[test]
fn a_write_to_a_reserved_toolset_name_rejects_the_project() {
    // The mirror. MSBuild refuses a file that writes a reserved name, whatever
    // the write's condition holds (MSB4004, #888), so the project has no
    // evaluation and the seed is withdrawn with everything else.
    let parsed = parse_with_real_sdk(&refused_write_before_the_sdk("MSBuildToolsPath"));
    let rejection = parsed
        .rejection
        .as_ref()
        .expect("MSB4004 rejects the project");
    assert!(
        matches!(
            &rejection.cause,
            RejectionCause::LoadTime(LoadTimeError::ReservedProperty { name })
                if name == "MSBuildToolsPath"
        ),
        "{rejection:#?}"
    );
    assert!(!parsed.property("MSBuildToolsPath").is_exact());
}

/// The other way a slot can be taken before the first SDK resolves: an import
/// whose gate the walker cannot decide, so the write inside it is one the walk
/// never saw and left no mark for. Real MSBuild decides the gate, performs the
/// write and keeps it, so an overridable seed there is a wrong commit unless
/// it is withheld.
///
/// Withholding is not the end of it: the name then reads as undefined, and the
/// SDK's `Condition="'$(Name)' == ''"` default idiom must not take that absence
/// as a fact either, since the real build holds a value (the hidden one, or the
/// toolset's own when the hidden import writes nothing). So the grid crosses
/// what the hidden import holds with how the body reads the name.
///
/// Graded against MSBuild, and the fixture's own claim (that the real build
/// reads the hidden value) is pinned too, so a gate MSBuild happened to
/// decide false cannot make the case pass vacuously.
///
/// `MSBuildExtensionsPath` is left out here: steering it at a decoy breaks the
/// real `Sdk.props` import, so MSBuild rejects the document and grades
/// nothing. `nuget_props_chain.rs` covers it against a decoy toolset tree.
#[test]
fn an_overridable_toolset_seed_is_withheld_behind_an_undecided_import() {
    let mut oracle = common::Oracle::spawn();
    // `Microsoft.Common.CurrentVersion.targets` compares `VisualStudioVersion`
    // numerically, so its spoof must be a number or MSBuild rejects the
    // document (MSB4086).
    for (name, spoof) in [
        ("MSBuildSDKsPath", "/SPOOFED"),
        ("MSBuildExtensionsPath32", "/SPOOFED"),
        ("VisualStudioVersion", "99.0"),
    ] {
        for hidden_writes in [true, false] {
            for default_fill in [false, true] {
                let tmp = TempDir::new().unwrap();
                let hidden = if hidden_writes {
                    format!("<PropertyGroup><{name}>{spoof}</{name}></PropertyGroup>")
                } else {
                    String::new()
                };
                std::fs::write(
                    tmp.path().join("hidden.props"),
                    format!("<Project>{hidden}</Project>"),
                )
                .expect("write hidden import");
                let fill = if default_fill {
                    format!("<{name} Condition=\"'$({name})' == ''\">/FALLBACK</{name}>")
                } else {
                    String::new()
                };
                let project_path = tmp.path().join("Demo.fsproj");
                let body = format!(
                    r#"<Project>
  <PropertyGroup>
    <X>abc</X>
    <TargetFramework>net10.0</TargetFramework>
  </PropertyGroup>
  <Import Project="hidden.props" Condition="'$(X)É' == '$(X)é'" />
  <Import Sdk="Microsoft.NET.Sdk" Project="Sdk.props" />
  <PropertyGroup>
    {fill}
    <Probe>$({name})</Probe>
  </PropertyGroup>
  <Import Sdk="Microsoft.NET.Sdk" Project="Sdk.targets" />
</Project>"#
                );
                std::fs::write(&project_path, &body).expect("write project");
                let case =
                    format!("{name}, hidden write {hidden_writes}, default fill {default_fill}");
                let parsed = parse_at_with_real_sdk(&body, &project_path);
                let theirs = oracle
                    .project(&body, &["Probe".to_string()], Some(&project_path), &[])
                    .unwrap_or_else(|| panic!("{case}: MSBuild rejects the fixture"));
                let theirs = theirs.get("Probe").map(String::as_str);
                if hidden_writes {
                    assert_eq!(
                        theirs,
                        Some(spoof),
                        "{case}: the fixture rests on the real build performing the hidden write",
                    );
                } else {
                    assert_ne!(
                        theirs,
                        Some("/FALLBACK"),
                        "{case}: the fixture rests on the real build holding the toolset's value",
                    );
                }
                let ours = parsed.properties.get("Probe").map(String::as_str);
                assert!(
                    parsed.property("Probe").untrusted_cause().is_some() || ours == theirs,
                    "certain-implies-exact violated for {case}: we committed {ours:?}, \
                     MSBuild reads {theirs:?}",
                );
            }
        }
    }
}
