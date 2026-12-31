//! [`ParsedProject::foreign_definitions`]: what the documents outside the entry
//! .NET SDK's version directory define, read off their text whatever the
//! conditions around each definition say, and
//! [`ParsedProject::hidden_content`], which says whether that list can be
//! complete.

use super::*;
use std::collections::BTreeSet;
use tempfile::TempDir;

/// A canonical-layout SDK under `tmp/dotnet/sdk/10.0.100`, whose `Sdk.props`
/// and `Sdk.targets` are `props` and `targets`, with `files` written relative
/// to the version directory; and its resolver.
fn canonical_sdk(
    tmp: &Path,
    props: &str,
    targets: &str,
    files: &[(&str, &str)],
) -> impl Fn(&str) -> Result<SdkResolution, SdkResolveError> + use<> {
    let version_dir = tmp.join("dotnet").join("sdk").join("10.0.100");
    let root = version_dir.join("Sdks").join("MySdk").join("Sdk");
    let props = write_at(&root, "Sdk.props", props);
    let targets = write_at(&root, "Sdk.targets", targets);
    for (name, text) in files {
        write_at(&version_dir, name, text);
    }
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

fn names(table: &BTreeMap<String, BTreeSet<PathBuf>>) -> Vec<&str> {
    table.keys().map(String::as_str).collect()
}

fn files_of<'a>(table: &'a BTreeMap<String, BTreeSet<PathBuf>>, name: &str) -> Vec<&'a str> {
    table[name]
        .iter()
        .map(|p| p.file_name().unwrap().to_str().unwrap())
        .collect()
}

#[test]
fn every_definition_outside_the_sdk_is_recorded_whatever_its_condition() {
    let tmp = TempDir::new().unwrap();
    let resolver = canonical_sdk(
        tmp.path(),
        &format!(
            r#"<Project>
  <PropertyGroup><FscToolPath>/sdk</FscToolPath></PropertyGroup>
  <Import Project="$(MSBuildThisFileDirectory)../../../FSharp/F.props" />
{COMMON_PROPS_BLOCK}</Project>"#
        ),
        r#"<Project>
  <Target Name="SdkTarget"><PropertyGroup><SdkInTarget>1</SdkInTarget></PropertyGroup></Target>
  <Import Project="$(MSBuildProjectDirectory)/user.targets" />
</Project>"#,
        &[(
            "FSharp/F.props",
            r#"<Project><PropertyGroup Condition="'$(Nope)' == 'x'"><DotnetFscCompilerPath>x</DotnetFscCompilerPath></PropertyGroup></Project>"#,
        )],
    );
    write_at(
        tmp.path(),
        "user.targets",
        r#"<Project>
  <Target Name="CoreCompile">
    <PropertyGroup><FscToolExe>other</FscToolExe></PropertyGroup>
    <CreateProperty Value="v"><Output TaskParameter="Value" PropertyName="Picked" /></CreateProperty>
    <CreateItem Include="a"><Output TaskParameter="Include" ItemName="NotAProperty" /></CreateItem>
  </Target>
</Project>"#,
    );
    write_at(
        tmp.path(),
        "Directory.Build.props",
        "<Project><PropertyGroup><FromDirectoryBuild>1</FromDirectoryBuild></PropertyGroup></Project>",
    );
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project Sdk="MySdk">
  <PropertyGroup Condition="'É' == 'Ê'"><Skipped>1</Skipped></PropertyGroup>
  <PropertyGroup Condition="'false' == 'true'"><Decided>1</Decided></PropertyGroup>
  <Choose>
    <When Condition="'$(Undecided)' == 'y'"><PropertyGroup><InChoose>1</InChoose></PropertyGroup></When>
  </Choose>
  <UsingTask TaskName="Fsc" AssemblyFile="/opt/My.Build.dll" />
  <ItemGroup><Compile Include="a.fs" /></ItemGroup>
</Project>"#,
    );
    let result = parse_file_with_sdk_env(&project_path, resolver, HashMap::new(), HashMap::new());
    assert_eq!(result.hidden_content, None);
    let foreign = &result.foreign_definitions;
    assert_eq!(
        names(&foreign.properties),
        [
            "decided",
            "fromdirectorybuild",
            "fsctoolexe",
            "inchoose",
            "picked",
            "skipped"
        ],
        "the SDK's own writes are not foreign, every other is, whatever its condition"
    );
    assert_eq!(
        files_of(&foreign.properties, "fsctoolexe"),
        ["user.targets"]
    );
    assert_eq!(
        files_of(&foreign.properties, "fromdirectorybuild"),
        ["Directory.Build.props"]
    );
    assert_eq!(files_of(&foreign.properties, "skipped"), ["Demo.fsproj"]);
    assert_eq!(
        names(&foreign.build_time_properties),
        ["fsctoolexe", "picked"],
        "a target's writes run at build time"
    );
    assert!(foreign.writes_property_at_build_time("FscToolExe"));
    assert!(!foreign.writes_property_at_build_time("Skipped"));
    assert_eq!(names(&foreign.targets), ["corecompile"]);
    assert_eq!(names(&foreign.tasks), ["fsc"]);
    assert_eq!(
        names(&foreign.items),
        ["compile", "notaproperty"],
        "an item group's elements and a task's item outputs define item types"
    );
    assert!(foreign.defines_item("Compile"));
    assert!(!foreign.defines_item("DisabledLanguageFeatures"));
}

#[test]
fn content_behind_an_undecidable_import_is_hidden() {
    let tmp = TempDir::new().unwrap();
    let resolver = canonical_sdk(tmp.path(), "<Project/>", "<Project/>", &[]);
    write_at(tmp.path(), "other.props", "<Project/>");
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project Sdk="MySdk">
  <Import Project="other.props" Condition="'É' == 'Ê'" />
</Project>"#,
    );
    let result = parse_file_with_sdk_env(&project_path, resolver, HashMap::new(), HashMap::new());
    assert!(
        result.hidden_content.is_some(),
        "{:?}",
        result.hidden_content
    );
}

#[test]
fn an_sdk_outside_the_canonical_layout_is_foreign_throughout() {
    let tmp = TempDir::new().unwrap();
    let (root, props, targets) = write_synthetic_sdk(
        tmp.path(),
        "MySdk",
        "<Project><PropertyGroup><FscToolPath>/sdk</FscToolPath></PropertyGroup></Project>",
        "<Project/>",
    );
    let project_path = write_at(tmp.path(), "Demo.fsproj", r#"<Project Sdk="MySdk" />"#);
    let result = parse_file_with_sdk(&project_path, |_| {
        Ok(SdkPaths {
            root: root.clone(),
            props: props.clone(),
            targets: targets.clone(),
        })
    });
    assert_eq!(
        names(&result.foreign_definitions.properties),
        ["fsctoolpath"]
    );
}

/// A name the build computes may be any name, and a task registration
/// answers to its short name under any namespace.
#[test]
fn the_queries_match_computed_names_and_short_task_names() {
    let parse = |text: &str| {
        let doc = crate::document::parse(text).unwrap();
        let mut foreign = ForeignDefinitions::default();
        foreign.record_document(doc.root_element(), Path::new("/w/x.targets"));
        foreign
    };
    let plain = parse(
        r#"<Project><UsingTask TaskName="My.Ns.Fsc" AssemblyFile="a.dll" /><Target Name="T"><PropertyGroup><A>1</A></PropertyGroup></Target></Project>"#,
    );
    assert!(plain.defines_task("Fsc"));
    assert!(plain.defines_task("fsc"));
    assert!(!plain.defines_task("Csc"));
    assert!(!plain.defines_task("Ns.Fsc.Other"));
    let nested =
        parse(r#"<Project><UsingTask TaskName="My.Tasks+Fsc" AssemblyFile="a.dll" /></Project>"#);
    assert!(nested.defines_task("Fsc") && !nested.defines_task("sc"));
    assert!(plain.defines_property("A") && !plain.defines_property("B"));
    assert!(plain.defines_target("t") && !plain.defines_target("CoreCompile"));
    let computed = parse(
        r#"<Project><Target Name="T"><CreateProperty Value="v"><Output TaskParameter="Value" PropertyName="$(Selector)" /></CreateProperty></Target><UsingTask TaskName="$(Task)" AssemblyFile="a.dll" /></Project>"#,
    );
    assert!(computed.defines_property("DotnetFscCompilerPath"));
    assert!(computed.writes_property_at_build_time("LangVersion"));
    assert!(computed.defines_task("Fsc"));
    assert!(!computed.defines_target("CoreCompile"));
}

/// An item element's children and its attributes beyond the item operations
/// are metadata, in an item group (inside a target or not) or an item
/// definition group. An item group's elements are item types; a definition
/// group's are recorded apart, as types given defaults.
#[test]
fn item_metadata_names_are_recorded() {
    let doc = crate::document::parse(
        r#"<Project>
  <ItemGroup Label="g">
    <Compile Include="a.fs" Exclude="b.fs" Condition="true" Link="x" Visible="false"><DependentUpon>b</DependentUpon></Compile>
    <Compile Update="a.fs" KeepMetadata="Link" MatchOnMetadata="Link" MatchOnMetadataOptions="CaseSensitive" />
    <Compile Remove="c.fs" RemoveMetadata="Visible" KeepDuplicates="false" />
    <Compile Include="d.fs"><Project>p</Project></Compile>
  </ItemGroup>
  <ItemDefinitionGroup><None><CopyToOutputDirectory>Always</CopyToOutputDirectory></None></ItemDefinitionGroup>
  <Target Name="T"><ItemGroup><Extra Include="e" Pack="true" /></ItemGroup></Target>
  <PropertyGroup><NotMetadata>1</NotMetadata></PropertyGroup>
</Project>"#,
    )
    .unwrap();
    let mut foreign = ForeignDefinitions::default();
    foreign.record_document(doc.root_element(), Path::new("/w/x.targets"));
    assert_eq!(names(&foreign.items), ["compile", "extra"]);
    assert_eq!(names(&foreign.item_definitions), ["none"]);
    assert_eq!(
        names(&foreign.item_metadata),
        [
            "copytooutputdirectory",
            "dependentupon",
            "link",
            "pack",
            "project",
            "visible"
        ]
    );
    assert_eq!(names(&foreign.properties), ["notmetadata"]);
    assert!(foreign.defines_metadata("Link") && !foreign.defines_metadata("Include"));
}

/// MSBuild decodes an escape in a name, so an escaped spelling may be any
/// name; and it does not read inside `<ProjectExtensions>`.
#[test]
fn an_escaped_name_matches_every_query_and_extensions_define_nothing() {
    let doc = crate::document::parse(
        r#"<Project>
  <Target Name="T"><CreateProperty Value="8.0"><Output TaskParameter="Value" PropertyName="Lang%56ersion" /></CreateProperty></Target>
  <ProjectExtensions><PropertyGroup><FscToolPath>x</FscToolPath></PropertyGroup><Target Name="CoreCompile" /></ProjectExtensions>
</Project>"#,
    )
    .unwrap();
    let mut foreign = ForeignDefinitions::default();
    foreign.record_document(doc.root_element(), Path::new("/w/x.targets"));
    assert!(foreign.writes_property_at_build_time("LangVersion"));
    assert_eq!(names(&foreign.targets), ["t"]);
    assert_eq!(names(&foreign.properties), ["lang%56ersion"]);
}

/// Whatever the project's `<ProjectExtensions>` holds, its own text included,
/// leaves the record as the empty element does.
#[test]
fn the_projects_extensions_leave_nothing_on_the_record() {
    let recorded = |document: &str| {
        let doc = crate::document::parse(document).unwrap();
        let mut foreign = ForeignDefinitions::default();
        foreign.record_document(doc.root_element(), Path::new("/w/x.targets"));
        format!("{foreign:?}")
    };
    let empty = recorded("<Project></Project>");
    for contents in [
        "",
        "$(P)",
        "a@(I)<!-- c -->%(M)",
        "<?p $(P)?>",
        "<A Condition=\"$(P)\">$(P)</A>",
        "<ItemGroup><Compile Include=\"*.fs\" Link=\"$(P)\" /></ItemGroup>",
    ] {
        let extensions = format!("<ProjectExtensions>{contents}</ProjectExtensions>");
        assert_eq!(
            recorded(&format!("<Project>{extensions}</Project>")),
            empty,
            "{contents}"
        );
    }
    // Only the project's own is skipped.
    assert_ne!(
        recorded(
            "<Project><PropertyGroup><ProjectExtensions>$(P)</ProjectExtensions></PropertyGroup></Project>"
        ),
        empty
    );
}

/// Only a file the walk reached as SDK content counts as a workload manifest:
/// one a project imports from a directory that happens to be named
/// `sdk-manifests` is foreign.
#[test]
fn a_user_import_named_like_a_workload_manifest_is_foreign() {
    let tmp = TempDir::new().unwrap();
    let resolver = canonical_sdk(tmp.path(), "<Project/>", "<Project/>", &[]);
    write_at(
        &tmp.path().join("sdk-manifests"),
        "WorkloadManifest.targets",
        r#"<Project><Target Name="Mine" /></Project>"#,
    );
    let project_path = write_at(
        tmp.path(),
        "Demo.fsproj",
        r#"<Project Sdk="MySdk"><Import Project="sdk-manifests/WorkloadManifest.targets" /></Project>"#,
    );
    let result = parse_file_with_sdk_env(&project_path, resolver, HashMap::new(), HashMap::new());
    assert_eq!(names(&result.foreign_definitions.targets), ["mine"]);
    assert!(result.workload_definitions.targets.is_empty());
}

/// The three things that decide if the web SDK's default for references is
/// harmless, written from every place and in every spelling. The SDK here holds
/// that default, and the real one's only write of the property that MSBuild
/// puts behind it. Those two alone leave the references certain.
#[test]
fn whoever_else_touches_the_web_sdks_reference_default_leaves_doubt() {
    const SUFFIX: &str = "_GlobalPropertiesToRemoveFromProjectReferences";
    let lower = SUFFIX.to_ascii_lowercase();
    let write = |name: &str| format!("<PropertyGroup><{name}>x</{name}></PropertyGroup>");
    let in_target = |body: &str| format!("<Target Name=\"T\">{body}</Target>");
    let output = |name: &str| {
        in_target(&format!(
            "<X><Output TaskParameter=\"Y\" PropertyName=\"{name}\" /></X>"
        ))
    };
    let default =
        |body: &str| format!("<ItemDefinitionGroup><ProjectReference {body}</ItemDefinitionGroup>");
    let doubted = [
        write(SUFFIX),
        write(&lower),
        format!("<PropertyGroup Condition=\"'a' == 'b'\"><{SUFFIX}>x</{SUFFIX}></PropertyGroup>"),
        in_target(&write(&lower)),
        output(SUFFIX),
        output(&lower),
        output(&SUFFIX.replacen('_', "%5F", 1)),
        output(&format!(" {SUFFIX} ")),
        write("webpublishprofilefile"),
        default("GlobalPropertiesToRemove=\"A\" />"),
        default("globalpropertiestoremove=\"A\" />"),
        default("><globalPropertiesToRemove>A</globalPropertiesToRemove></ProjectReference>"),
    ];
    let certain = [
        String::new(),
        default("globalpropertiestoremove=\"webPublishProfileFile\" />"),
        // A property that a target sets is no global.
        in_target(&write("WebPublishProfileFile")),
        write("GlobalPropertiesToRemove"),
        // The evaluator's documentation says that this isn't covered.
        output("$(Name)"),
    ];
    for place in ["the project", "an import", "a workload's manifest"] {
        for (text, doubt) in doubted
            .iter()
            .map(|text| (text, true))
            .chain(certain.iter().map(|text| (text, false)))
        {
            let tmp = TempDir::new().unwrap();
            let at = |this: &str| if this == place { text.as_str() } else { "" };
            let targets = format!(
                "<Project>{}{}<Import Project=\"WorkloadManifest.targets\" Sdk=\"Manifests\" /></Project>",
                default(
                    "><GlobalPropertiesToRemove>%(GlobalPropertiesToRemove);WebPublishProfileFile</GlobalPropertiesToRemove></ProjectReference>"
                ),
                in_target(&format!(
                    "<PropertyGroup><{SUFFIX}>$({SUFFIX});OutputPath</{SUFFIX}></PropertyGroup>"
                )),
            );
            let resolver = canonical_sdk(tmp.path(), "<Project/>", &targets, &[]);
            // The SDK reaches a workload's manifests through a resolver of its
            // own.
            let manifests = tmp.path().join("dotnet/sdk-manifests/m");
            let manifest = write_at(
                &manifests,
                "WorkloadManifest.targets",
                &format!(
                    "<Project>{}{}</Project>",
                    write("FromTheManifest"),
                    at("a workload's manifest")
                ),
            );
            let resolver = move |name: &str| {
                if name == "Manifests" {
                    Ok(SdkResolution::from(SdkPaths {
                        root: manifests.clone(),
                        props: manifest.clone(),
                        targets: manifest.clone(),
                    }))
                } else {
                    resolver(name)
                }
            };
            write_at(
                tmp.path(),
                "mine.props",
                &format!("<Project>{}</Project>", at("an import")),
            );
            let project = write_at(
                tmp.path(),
                "Demo.fsproj",
                &format!(
                    "<Project Sdk=\"MySdk\"><Import Project=\"mine.props\" />{}<ItemGroup>\
                     <ProjectReference Include=\"B.fsproj\" /></ItemGroup></Project>",
                    at("the project")
                ),
            );
            let result =
                parse_file_with_sdk_env(&project, resolver, HashMap::new(), HashMap::new());
            assert!(
                names(&result.workload_definitions.properties).contains(&"fromthemanifest"),
                "the manifest is taken for one"
            );
            assert_eq!(
                result.project_references_uncertain, doubt,
                "{text} in {place}"
            );
        }
    }
    // Not in any file: a global, or a variable of the environment.
    for name in [SUFFIX, "WebPublishProfileFile"] {
        for global in [true, false] {
            let tmp = TempDir::new().unwrap();
            let targets = format!(
                "<Project>{}</Project>",
                default("GlobalPropertiesToRemove=\"WebPublishProfileFile\" />")
            );
            let resolver = canonical_sdk(tmp.path(), "<Project/>", &targets, &[]);
            let project = write_at(
                tmp.path(),
                "Demo.fsproj",
                "<Project Sdk=\"MySdk\"><ItemGroup><ProjectReference Include=\"B.fsproj\" /></ItemGroup></Project>",
            );
            let set = HashMap::from([(name.to_owned(), "x".to_owned())]);
            let (globals, environment) = if global {
                (set, HashMap::new())
            } else {
                (HashMap::new(), set)
            };
            let result = parse_file_with_sdk_env(&project, resolver, globals, environment);
            assert!(
                result.project_references_uncertain,
                "{name}, as a global: {global}"
            );
        }
    }
}

/// A workload that changes the references is as good as a project that does:
/// the SDK alone has to decide them.
#[test]
fn a_workload_that_changes_references_is_doubted() {
    use crate::AssemblyReferencesUnknown;
    let known = |target: &str| {
        let tmp = TempDir::new().unwrap();
        let sdk = canonical_sdk(
            tmp.path(),
            "<Project/>",
            r#"<Project><Import Project="WorkloadManifest.targets" Sdk="Work" /></Project>"#,
            &[],
        );
        let manifests = tmp.path().join("dotnet/sdk-manifests/10.0.100/mine");
        let targets = write_at(
            &manifests,
            "WorkloadManifest.targets",
            &format!("<Project><Target Name=\"T\">{target}</Target></Project>"),
        );
        let resolver = move |name: &str| match name {
            "Work" => Ok(SdkResolution::from(SdkPaths {
                root: manifests.clone(),
                props: targets.clone(),
                targets: targets.clone(),
            })),
            _ => sdk(name),
        };
        let project = write_at(tmp.path(), "Demo.fsproj", r#"<Project Sdk="MySdk" />"#);
        let parsed = parse_file_with_sdk_env(&project, resolver, HashMap::new(), HashMap::new());
        assert_eq!(names(&parsed.workload_definitions.targets), ["t"]);
        parsed.assembly_references().map(|_| ())
    };
    assert_eq!(known(""), Verdict::Certain(()));
    assert_eq!(
        known("<ItemGroup><Reference Remove=\"A\" /></ItemGroup>"),
        Verdict::Unknown(AssemblyReferencesUnknown::ChangedBy("Reference"))
    );
}

/// A file of the SDK that a project imports itself is recorded; the SDK's
/// own `Sdk.props`/`Sdk.targets`, reached through the `Sdk` attribute, and the
/// files the SDK imports are not.
#[test]
fn an_sdk_file_the_project_imports_itself_is_recorded() {
    let tmp = TempDir::new().unwrap();
    let resolver = canonical_sdk(
        tmp.path(),
        r#"<Project><Import Project="$(MSBuildThisFileDirectory)../../../Inner.props" /></Project>"#,
        "<Project/>",
        &[
            ("Inner.props", "<Project/>"),
            ("Other.targets", "<Project/>"),
        ],
    );
    let plain = write_at(tmp.path(), "Plain.fsproj", r#"<Project Sdk="MySdk" />"#);
    let result = parse_file_with_sdk_env(&plain, &resolver, HashMap::new(), HashMap::new());
    assert!(
        result.sdk_files_imported_from_outside.is_empty(),
        "{:?}",
        result.sdk_files_imported_from_outside
    );
    let importing = write_at(
        tmp.path(),
        "Importing.fsproj",
        r#"<Project Sdk="MySdk"><Import Project="dotnet/sdk/10.0.100/Other.targets" /></Project>"#,
    );
    let result = parse_file_with_sdk_env(&importing, &resolver, HashMap::new(), HashMap::new());
    let names: Vec<_> = result
        .sdk_files_imported_from_outside
        .iter()
        .map(|p| p.file_name().unwrap().to_str().unwrap())
        .collect();
    assert_eq!(names, ["Other.targets"]);
}

/// A project's choice of the targets a build runs is recorded.
#[test]
fn a_target_selection_is_recorded() {
    let doc = crate::document::parse(
        r#"<Project Sdk="Microsoft.NET.Sdk" DefaultTargets="Clean" InitialTargets=" "><PropertyGroup /></Project>"#,
    )
    .unwrap();
    let mut foreign = ForeignDefinitions::default();
    foreign.record_document(doc.root_element(), Path::new("/w/App.fsproj"));
    assert_eq!(names(&foreign.target_selections), ["defaulttargets"]);
    assert!(foreign.defines_build_code());
}

/// What an item writes that MSBuild reads otherwise than the names and texts of
/// its attributes say: a namespace declaration is a metadatum, a prefixed
/// attribute is one of its whole name, and a metadatum holding markup is parsed
/// again, which can join an expansion out of what a comment parts. Each is on
/// record, for a reader that admits only names it knows and literal text
/// (`fsc::compiled_assembly_name`).
#[test]
fn metadata_msbuild_reads_otherwise_than_as_written_are_recorded() {
    let on = |list: &std::collections::BTreeMap<String, BTreeSet<PathBuf>>, name: &str| {
        list.contains_key(name)
    };
    // Each item, a metadatum it writes, and whether its text is literal.
    for (item, metadatum, literal) in [
        ("<Compile Include=\"a.fs\" Link=\"b.fs\" />", "link", true),
        (
            "<Compile Include=\"a.fs\"><Link>b<!--c-->.fs</Link></Compile>",
            "link",
            true,
        ),
        (
            "<Compile Include=\"a.fs\" xmlns=\"urn:x\" />",
            "xmlns",
            true,
        ),
        (
            "<Compile Include=\"a.fs\" xmlns=\"urn:$(P)\" />",
            "xmlns",
            false,
        ),
        (
            "<Compile Include=\"a.fs\" xmlns:p=\"urn:x\" />",
            "xmlns:p",
            true,
        ),
        (
            "<Compile Include=\"a.fs\" xmlns:p=\"urn:x\" p:Link=\"b.fs\" />",
            "p:link",
            true,
        ),
        (
            "<Compile Include=\"a.fs\" Link=\"%&lt;!--c--&gt;(Filename)\" />",
            "link",
            false,
        ),
        (
            "<Compile Include=\"a&lt;b.fs\" Link=\"b.fs\" />",
            "link",
            true,
        ),
        (
            "<Compile Include=\"a.fs\" Link=\"a&lt;b\" />",
            "link",
            false,
        ),
        (
            "<Compile Include=\"a.fs\"><Link>%<!--c-->(Filename)</Link></Compile>",
            "link",
            false,
        ),
        (
            "<Compile Include=\"a.fs\"><projectextensions>b</projectextensions></Compile>",
            "projectextensions",
            true,
        ),
        (
            "<Compile Include=\"a.fs\"><Link>a<b/></Link></Compile>",
            "link",
            false,
        ),
        (
            "<Compile Include=\"a.fs\"><Link>a<?b c?></Link></Compile>",
            "link",
            false,
        ),
    ] {
        for (open, close) in [
            ("<ItemGroup>", "</ItemGroup>"),
            ("<ItemDefinitionGroup>", "</ItemDefinitionGroup>"),
        ] {
            let item = if open == "<ItemGroup>" {
                item.to_owned()
            } else {
                item.replace(" Include=\"a.fs\"", "")
                    .replace(" Include=\"a&lt;b.fs\"", "")
            };
            let tmp = TempDir::new().unwrap();
            let project = write_at(
                tmp.path(),
                "p.fsproj",
                &format!("<Project>{open}{item}{close}</Project>"),
            );
            let foreign = parse_file(&project).foreign_definitions;
            assert!(
                on(&foreign.item_metadata, metadatum),
                "{item}: {foreign:#?}"
            );
            assert_eq!(
                foreign.expanding.is_empty(),
                literal,
                "{item}: {foreign:#?}"
            );
        }
    }
}

/// MSBuild runs a target whose name is blank (`<Target Name=" "
/// BeforeTargets="Build">`), so it is build code like any other; a name's
/// blanks are its own, and a query sees past them.
#[test]
fn a_blank_name_defines_a_target() {
    for (document, target) in [
        ("<Project><Target Name=\" \" /></Project>", " "),
        ("<Project><Target Name=\" Mine\" /></Project>", " mine"),
    ] {
        let doc = crate::document::parse(document).unwrap();
        let mut foreign = ForeignDefinitions::default();
        foreign.record_document(doc.root_element(), Path::new("/w/x.targets"));
        assert_eq!(names(&foreign.targets), [target]);
        assert!(foreign.defines_build_code());
        assert!(foreign.defines_target(target));
        assert_eq!(foreign.defines_target("Mine"), target == " mine");
    }
}
