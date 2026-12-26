//! The toolset's product version, seeded as `VisualStudioVersion` and as
//! `MSBuildAssemblyVersion` when an SDK in the canonical .NET layout
//! (`…/sdk/<version>/Sdks/<name>/Sdk`) resolves. MSBuild defines both before
//! evaluation starts. The environment, a caller global or any earlier write
//! displaces `VisualStudioVersion`, so its seed must defer to all of them, and
//! to content the walk could not see before the SDK resolved.
//! `MSBuildAssemblyVersion` is reserved, so nothing displaces it.
//!
//! The toolset's version also decides whether its F# targets read `CompileOrder`.

use super::*;
use tempfile::TempDir;

/// A canonical-layout SDK under `tmp/dotnet/sdk/<version>`, and its resolver.
fn canonical_sdk(
    tmp: &Path,
    version: &str,
) -> impl Fn(&str) -> Result<SdkResolution, SdkResolveError> + use<> {
    canonical_sdk_with_targets(tmp, version, "<Project/>")
}

/// [`canonical_sdk`] whose `Sdk.targets` is `targets`.
fn canonical_sdk_with_targets(
    tmp: &Path,
    version: &str,
    targets: &str,
) -> impl Fn(&str) -> Result<SdkResolution, SdkResolveError> + use<> {
    let root = tmp
        .join("dotnet")
        .join("sdk")
        .join(version)
        .join("Sdks")
        .join("MySdk")
        .join("Sdk");
    let props = write_at(&root, "Sdk.props", "<Project/>");
    let targets = write_at(&root, "Sdk.targets", targets);
    move |name: &str| {
        if name == "MySdk" {
            Ok(SdkResolution::from(SdkPaths {
                root: root.clone(),
                props: props.clone(),
                targets: targets.clone(),
            }))
        } else {
            Err(SdkResolveError::NotFound)
        }
    }
}

/// The F# targets of an SDK older than 8.0.400 do not read `CompileOrder`, and
/// leave each Compile item where the documents put it; a later SDK's sort by it.
/// A project can import another SDK's targets than its own (`FSharpTargetsShim`),
/// so on the older one a bucket, written on the item, on an `Update` or as an
/// element, declines, one no target knows too. The list still holds every file,
/// where the documents put it, for a reader that asks no order of it. Without a
/// bucket the order is the same under either.
///
/// The toolset decides, so a project that only imports an SDK's files is read as
/// one that names it. And an SDK directory that is a link is the SDK of the name it
/// was selected by, whatever its real directory is called.
#[test]
fn the_toolset_decides_whether_compile_order_is_read() {
    let plain = r#"<Compile Include="A.fs;B.fs" CompileOrder="" />
    <CompileAfter Include="After.fs" CompileOrder="CompileFirst" />
    <CompileBefore Include="Before.fs" />"#;
    let in_place: &[&str] = &["Before.fs", "A.fs", "B.fs", "After.fs"];
    let c_in_place: &[&str] = &["Before.fs", "A.fs", "B.fs", "C.fs", "After.fs"];
    // Each write, the order a target that reads it gives, and the documents'.
    let writes: &[(&str, &[&str], &[&str])] = &[
        (
            r#"<Compile Include="C.fs" CompileOrder="CompileFirst" />"#,
            &["C.fs", "Before.fs", "A.fs", "B.fs", "After.fs"],
            c_in_place,
        ),
        (
            r#"<Compile Include="C.fs" CompileOrder="NoSuchBucket" />"#,
            in_place,
            c_in_place,
        ),
        (
            r#"<Compile Include="C.fs"><CompileOrder>CompileLast</CompileOrder></Compile>"#,
            &["Before.fs", "A.fs", "B.fs", "After.fs", "C.fs"],
            c_in_place,
        ),
        (
            r#"<Compile Update="A.fs" CompileOrder="CompileLast" />"#,
            &["Before.fs", "B.fs", "After.fs", "A.fs"],
            in_place,
        ),
    ];
    let (first, none) = (writes[0], ("", in_place, in_place));
    for (version, reads) in [
        ("8.0.134", false),
        ("8.0.319", false),
        ("8.0.400", true),
        ("10.0.401", true),
    ] {
        // `1` is a version, and an older one; `current` is none.
        for ((write, sorted, as_written), imported, linked_to) in
            writes.iter().map(|write| (*write, false, None)).chain([
                (none, false, None),
                (none, true, None),
                (first, true, None),
                (first, false, Some("1")),
                (first, false, Some("current")),
            ])
        {
            if linked_to.is_some() && !cfg!(unix) {
                continue;
            }
            let items = format!("<ItemGroup>{plain}{write}</ItemGroup>");
            let project = if imported {
                format!(
                    r#"<Project><Import Project="Sdk.props" Sdk="MySdk" />{items}<Import Project="Sdk.targets" Sdk="MySdk" /></Project>"#
                )
            } else {
                format!(r#"<Project Sdk="MySdk">{items}</Project>"#)
            };
            let tmp = TempDir::new().unwrap();
            let project_path = write_at(tmp.path(), "Demo.fsproj", &project);
            let resolver = canonical_sdk(tmp.path(), version);
            #[cfg(unix)]
            if let Some(real) = linked_to {
                let selected = tmp.path().join("dotnet/sdk").join(version);
                let real = tmp.path().join("dotnet").join(real);
                std::fs::rename(&selected, &real).unwrap();
                std::os::unix::fs::symlink(&real, &selected).unwrap();
            }
            let result =
                parse_file_with_sdk_env(&project_path, resolver, HashMap::new(), HashMap::new());
            let case = format!("{version}, linked to {linked_to:?}: {project}");
            let named = result.diagnostics.iter().any(|d| {
                matches!(
                    &d.kind,
                    DiagnosticKind::UnsupportedItemOperation { operation }
                        if operation.contains("F# targets do not read")
                )
            });
            let declines = !reads && !write.is_empty();
            assert_eq!(
                (result.items_uncertain, named),
                (declines, declines),
                "{case}: {:#?}",
                result.diagnostics
            );
            let files: Vec<_> = result
                .items
                .iter()
                .map(|item| item.include.file_name().unwrap().to_str().unwrap())
                .collect();
            assert_eq!(files, if reads { sorted } else { as_written }, "{case}");
        }
    }
}

/// An overridable toolset name the project may have written before the SDK
/// resolved, by a write the walk refused or one under a gate it could not
/// decide, is no slot for the toolset's seed: MSBuild holds the project's
/// value there (#1049, measured on SDK 10.0.401), so the slot stays unbound,
/// and a read of it, or of a name copied from it, declines.
///
/// Each row is a name, a way to write it that the walk cannot settle, and a
/// place the SDK resolves: an explicit import before the read in the body, or
/// the project's own `Sdk` with the read in `Sdk.targets`, whose resolution
/// seeds again. A seed into the slot would leave every read inexact all the
/// same where the slot's trust is already doubted, so each row also holds the
/// raw values: neither the name nor its copy holds the seed, and the copy is
/// empty, which is what the build-blind table holds of an unbound name. Under
/// the project's own `Sdk`, `Sdk.props` seeds the slot before the body runs,
/// as the toolset defines the name before MSBuild reads the project, so an
/// undecided write there leaves that earlier value bound, doubted: those rows
/// hold the reads alone. A refused write unbinds the slot, so `Sdk.targets`'s
/// resolution is a seed after the write there too.
#[test]
fn a_seed_never_fills_a_slot_the_project_may_have_written() {
    const NAMES: [&str; 3] = [
        "MSBuildExtensionsPath32",
        "MSBuildSDKsPath",
        "MSBuildExtensionsPath",
    ];
    // The write, whether the walk refuses it (rather than leaving its gate
    // undecided), and the text it sits in, with `{w}` for the property element.
    let writes = |name: &str| {
        let refused = format!("<{name}>$([System.String]::Copy('1.0'))</{name}>");
        let plain = format!("<{name}>1.0</{name}>");
        let gated = format!("<{name} Condition=\"'É' == 'é'\">1.0</{name}>");
        [
            (
                refused.clone(),
                true,
                format!("<PropertyGroup>{refused}</PropertyGroup>"),
            ),
            (
                gated.clone(),
                false,
                format!("<PropertyGroup>{gated}</PropertyGroup>"),
            ),
            (
                plain.clone(),
                false,
                format!("<PropertyGroup Condition=\"'É' == 'é'\">{plain}</PropertyGroup>"),
            ),
            (
                plain.clone(),
                false,
                format!(
                    "<Choose><When Condition=\"'É' == 'é'\"><PropertyGroup>{plain}</PropertyGroup></When></Choose>"
                ),
            ),
            (
                refused.clone(),
                true,
                format!(
                    "<Choose><When Condition=\"'a' == 'a'\"><PropertyGroup>{refused}</PropertyGroup></When></Choose>"
                ),
            ),
        ]
    };
    let mut rows = 0;
    for name in NAMES {
        for (write, refused, text) in writes(name) {
            for own_sdk in [false, true] {
                rows += 1;
                let row = format!("{name}: {text}, own Sdk {own_sdk}");
                let read = format!("<PropertyGroup><A>$({name})</A></PropertyGroup>");
                let tmp = TempDir::new().unwrap();
                let (resolver, body) = if own_sdk {
                    (
                        canonical_sdk_with_targets(
                            tmp.path(),
                            "10.0.100",
                            &format!("<Project>{read}</Project>"),
                        ),
                        format!("<Project Sdk=\"MySdk\">{text}</Project>"),
                    )
                } else {
                    (
                        canonical_sdk_with_targets(tmp.path(), "10.0.100", "<Project/>"),
                        format!(
                            "<Project>{text}<Import Project=\"Sdk.props\" Sdk=\"MySdk\" />{read}</Project>"
                        ),
                    )
                };
                let project_path = write_at(tmp.path(), "Demo.fsproj", &body);
                let result = parse_file_with_sdk_env(
                    &project_path,
                    resolver,
                    HashMap::new(),
                    HashMap::new(),
                );
                let seed = tmp.path().join("dotnet").join("sdk");
                let seed = seed.to_string_lossy();
                assert!(
                    !result.property(name).is_exact(),
                    "{row}: {name} reads {:?}",
                    result.property(name)
                );
                if refused {
                    assert_eq!(
                        result.property(name),
                        PropertyRead::UnsetInexact(crate::InexactUnset::Refused),
                        "{row} ({write})"
                    );
                }
                assert!(
                    result.property("A").untrusted_cause().is_some(),
                    "{row}: A reads {:?}",
                    result.property("A")
                );
                // Whether the toolset seeded the slot before the write.
                if own_sdk && !refused {
                    continue;
                }
                for raw in [name, "A"] {
                    let held = result.properties.get(raw).map(String::as_str);
                    assert!(
                        !held.unwrap_or_default().contains(seed.as_ref()),
                        "{row}: {raw} holds the toolset's seed {held:?}"
                    );
                }
                assert_eq!(
                    result.properties.get("A").map(String::as_str),
                    Some(""),
                    "{row}: A copies an unbound slot"
                );
            }
        }
    }
    assert_eq!(rows, NAMES.len() * 5 * 2);
}

/// `Seen`, the body's copy of `$(VisualStudioVersion)`, when committed.
fn committed_seen(result: &ParsedProject) -> Option<&str> {
    let value = result.properties.get("Seen")?;
    (!result.property("Seen").untrusted_cause().is_some()).then_some(value.as_str())
}

const COPY: &str = "<PropertyGroup><Seen>$(VisualStudioVersion)</Seen></PropertyGroup>";

#[test]
fn a_release_sdk_seeds_its_toolset_visual_studio_version() {
    for (version, expected) in [("10.0.100", Some("18.0")), ("9.0.300", Some("17.0"))] {
        let tmp = TempDir::new().unwrap();
        let resolver = canonical_sdk(tmp.path(), version);
        let project_path = write_at(
            tmp.path(),
            "Demo.fsproj",
            &format!(r#"<Project Sdk="MySdk">{COPY}</Project>"#),
        );
        let result =
            parse_file_with_sdk_env(&project_path, resolver, HashMap::new(), HashMap::new());
        assert_eq!(committed_seen(&result), expected, "SDK {version}");
    }
}

#[test]
fn a_prerelease_sdk_seeds_nothing() {
    let tmp = TempDir::new().unwrap();
    let resolver = canonical_sdk(tmp.path(), "10.0.100-preview.3.25201.16");
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        &format!(r#"<Project Sdk="MySdk">{COPY}</Project>"#),
    );
    let result = parse_file_with_sdk_env(&project_path, resolver, HashMap::new(), HashMap::new());
    assert_eq!(committed_seen(&result), None);
}

#[test]
fn the_environment_and_a_global_displace_the_seed() {
    let tmp = TempDir::new().unwrap();
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        &format!(r#"<Project Sdk="MySdk">{COPY}</Project>"#),
    );
    let env = HashMap::from([("VisualStudioVersion".to_string(), "16.0".to_string())]);
    let result = parse_file_with_sdk_env(
        &project_path,
        canonical_sdk(tmp.path(), "10.0.100"),
        HashMap::new(),
        env,
    );
    assert_eq!(committed_seen(&result), Some("16.0"));

    let globals = HashMap::from([("VisualStudioVersion".to_string(), "15.0".to_string())]);
    let result = parse_file_with_sdk_env(
        &project_path,
        canonical_sdk(tmp.path(), "10.0.100"),
        globals,
        HashMap::new(),
    );
    assert_eq!(committed_seen(&result), Some("15.0"));
}

/// An import the walk cannot decide may have written `VisualStudioVersion`
/// before the SDK resolves; the hidden write leaves no trust record, so only
/// the walk's opacity says the slot may be taken.
#[test]
fn an_undecided_import_before_the_sdk_withholds_the_seed() {
    let tmp = TempDir::new().unwrap();
    write_at(
        tmp.path(),
        "hidden.props",
        "<Project><PropertyGroup><VisualStudioVersion>99.0</VisualStudioVersion></PropertyGroup></Project>",
    );
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        &format!(
            r#"<Project>
  <Import Project="hidden.props" Condition="'É' == 'é'" />
  <Import Sdk="MySdk" Project="Sdk.props" />
  {COPY}
</Project>"#
        ),
    );
    let result = parse_file_with_sdk_env(
        &project_path,
        canonical_sdk(tmp.path(), "10.0.100"),
        HashMap::new(),
        HashMap::new(),
    );
    assert_eq!(
        committed_seen(&result),
        None,
        "diagnostics: {:?}",
        result.diagnostics
    );
}

/// `Seen`, the body's copy of `$(MSBuildAssemblyVersion)`.
const COPY_ASSEMBLY_VERSION: &str =
    "<PropertyGroup><Seen>$(MSBuildAssemblyVersion)</Seen></PropertyGroup>";

#[test]
fn a_release_sdk_seeds_its_toolset_assembly_version() {
    for (version, expected) in [
        ("10.0.100", Some("18.0")),
        ("9.0.300", Some("17.0")),
        ("10.0.100-preview.3.25201.16", None),
        ("7.0.410", None),
    ] {
        let tmp = TempDir::new().unwrap();
        let resolver = canonical_sdk(tmp.path(), version);
        let project_path = write_at(
            tmp.path(),
            "Demo.fsproj",
            &format!(r#"<Project Sdk="MySdk">{COPY_ASSEMBLY_VERSION}</Project>"#),
        );
        let result =
            parse_file_with_sdk_env(&project_path, resolver, HashMap::new(), HashMap::new());
        assert_eq!(committed_seen(&result), expected, "SDK {version}");
    }
}

/// The name is reserved: MSBuild ignores an environment variable of it.
#[test]
fn the_environment_does_not_displace_the_assembly_version() {
    let tmp = TempDir::new().unwrap();
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        &format!(r#"<Project Sdk="MySdk">{COPY_ASSEMBLY_VERSION}</Project>"#),
    );
    let env = HashMap::from([("MSBuildAssemblyVersion".to_string(), "9.9".to_string())]);
    let result = parse_file_with_sdk_env(
        &project_path,
        canonical_sdk(tmp.path(), "10.0.100"),
        HashMap::new(),
        env,
    );
    assert_eq!(committed_seen(&result), Some("18.0"));
}

/// MSBuild refuses a write to the name wherever it sits, so content the walk
/// could not see before the SDK resolved cannot have taken the slot.
#[test]
fn an_undecided_import_before_the_sdk_keeps_the_assembly_version() {
    let tmp = TempDir::new().unwrap();
    write_at(tmp.path(), "hidden.props", "<Project />");
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        &format!(
            r#"<Project>
  <Import Project="hidden.props" Condition="'É' == 'é'" />
  <Import Sdk="MySdk" Project="Sdk.props" />
  {COPY_ASSEMBLY_VERSION}
</Project>"#
        ),
    );
    let result = parse_file_with_sdk_env(
        &project_path,
        canonical_sdk(tmp.path(), "10.0.100"),
        HashMap::new(),
        HashMap::new(),
    );
    assert_eq!(
        result.property("MSBuildAssemblyVersion").value(),
        Some("18.0"),
        "diagnostics: {:?}",
        result.diagnostics
    );
}

/// The toolset is the first SDK's. Where that one's product version is not
/// probed, a later SDK from a probed version directory seeds nothing.
#[test]
fn a_later_sdk_does_not_seed_the_assembly_version_the_first_declined() {
    for (first, later, expected) in [
        ("10.0.100-preview.3.25201.16", "10.0.100", None),
        ("9.0.300", "10.0.100", Some("17.0")),
    ] {
        let tmp = TempDir::new().unwrap();
        let sdk_root = |version: &str, name: &str| {
            let root = tmp
                .path()
                .join("dotnet")
                .join("sdk")
                .join(version)
                .join("Sdks")
                .join(name)
                .join("Sdk");
            let props = write_at(&root, "Sdk.props", "<Project/>");
            let targets = write_at(&root, "Sdk.targets", "<Project/>");
            SdkPaths {
                root,
                props,
                targets,
            }
        };
        let first_sdk = sdk_root(first, "First");
        let later_sdk = sdk_root(later, "Later");
        let resolver = move |name: &str| match name {
            "First" => Ok(SdkResolution::from(first_sdk.clone())),
            "Later" => Ok(SdkResolution::from(later_sdk.clone())),
            _ => Err(SdkResolveError::NotFound),
        };
        let project_path = write_at(
            tmp.path(),
            "Demo.fsproj",
            &format!(
                r#"<Project Sdk="First">
  <Import Sdk="Later" Project="Sdk.props" />
  {COPY_ASSEMBLY_VERSION}
</Project>"#
            ),
        );
        let result =
            parse_file_with_sdk_env(&project_path, resolver, HashMap::new(), HashMap::new());
        assert_eq!(committed_seen(&result), expected, "first SDK {first}");
    }
}
