//! Where a project's generated sources lie: a `Compile` item written with
//! `$(IntermediateOutputPath)`, as projects that use FsLex and FsYacc write
//! theirs, against MSBuild's.
//!
//! The grid crosses the ways a project moves its intermediate folder
//! ([`LAYOUTS`]) with the ways it names a file there ([`INCLUDES`]), on the
//! real SDK. MSBuild may spell a separator in the folder's path `\` or `/`, by
//! what the directory it's started from holds, so it evaluates each project from
//! two: one that holds neither `obj` nor `bin`, and one that holds both, as the
//! project's own does. For each project:
//!
//! - if we commit to the `Compile` list, it is MSBuild's, file by file, from
//!   every start;
//! - if we commit to the text of a property, MSBuild has that text from every
//!   start. This includes properties that a condition on the folder's path sets
//!   ([`WATCHERS`]). The exceptions are pinned.
//!
//! The path's text moves with the start, so only a file named by it can be
//! committed to. [`TEXT_USES`] are Compile items that use it for something else.
//!
//! The pinned exceptions are paths that the SDK adds no framework's name to. We
//! commit to their text as we do to `obj\` itself, the known gap (#993) that
//! `path_fixup_expansion_diff` measures.
//!
//! A second test asks when a build generates such a file again
//! ([`a_source_is_to_be_generated_when_the_packages_targets_would_make_it`]).
//!
//! What we commit to is pinned in
//! `tests/manifests/generated_source_path_diff.txt`, so the test can't pass by
//! declining.

#![cfg(unix)]

use crate::common::{self, Oracle};

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::{
    ProjectFile, PropertyRead, SdkResolver, glob_resolver, resolve_sdk, workloads,
};
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};
use tempfile::TempDir;

/// A way to set the intermediate folder.
struct Layout {
    name: &'static str,
    /// What `Directory.Build.props` sets.
    props: &'static str,
    /// What the project sets.
    project: &'static str,
    /// The global properties, beside `Configuration` and `Platform`.
    globals: Globals,
}

const fn layout(name: &'static str, props: &'static str, project: &'static str) -> Layout {
    Layout {
        name,
        props,
        project,
        globals: &[],
    }
}

const NET10: &str = "<TargetFramework>net10.0</TargetFramework>";

const LAYOUTS: &[Layout] = &[
    layout("plain", "", ""),
    layout(
        "no-framework-folder",
        "",
        "<AppendTargetFrameworkToOutputPath>false</AppendTargetFrameworkToOutputPath>",
    ),
    layout(
        "own-path",
        "",
        "<IntermediateOutputPath>gen\\</IntermediateOutputPath>",
    ),
    layout(
        "own-path-without-a-slash",
        "",
        "<IntermediateOutputPath>gen/out</IntermediateOutputPath>",
    ),
    layout(
        "own-path-from-the-configuration",
        "",
        "<IntermediateOutputPath>gen\\$(Configuration)\\</IntermediateOutputPath>",
    ),
    layout(
        "own-absolute-path",
        "",
        "<IntermediateOutputPath>$(MSBuildProjectDirectory)\\gen\\</IntermediateOutputPath>",
    ),
    layout(
        "own-path-in-props",
        "<IntermediateOutputPath>gen\\</IntermediateOutputPath>",
        "",
    ),
    layout(
        "own-base-in-props",
        "<BaseIntermediateOutputPath>$(MSBuildThisFileDirectory)shared\\obj\\</BaseIntermediateOutputPath>",
        "",
    ),
    layout(
        "artifacts",
        "<UseArtifactsOutput>true</UseArtifactsOutput>",
        "",
    ),
    layout(
        "artifacts-path",
        "<ArtifactsPath>$(MSBuildThisFileDirectory)out\\of the\\way</ArtifactsPath>",
        "",
    ),
    layout(
        "artifacts-without-project-names",
        "<UseArtifactsOutput>true</UseArtifactsOutput>\
         <IncludeProjectNameInArtifactsPaths>false</IncludeProjectNameInArtifactsPaths>",
        "",
    ),
    layout(
        "artifacts-own-path",
        "<UseArtifactsOutput>true</UseArtifactsOutput>",
        "<IntermediateOutputPath>gen\\</IntermediateOutputPath>",
    ),
    layout(
        "artifacts-set-too-late",
        "",
        "<UseArtifactsOutput>true</UseArtifactsOutput>",
    ),
    layout(
        "runtime-identifier",
        "",
        "<RuntimeIdentifier>linux-x64</RuntimeIdentifier>",
    ),
    layout(
        "artifacts-runtime-identifier",
        "<UseArtifactsOutput>true</UseArtifactsOutput>",
        "<RuntimeIdentifier>linux-x64</RuntimeIdentifier>",
    ),
    Layout {
        globals: &[("Configuration", "Release")],
        ..layout("release", "", "")
    },
    Layout {
        globals: &[("Platform", "x64")],
        ..layout("platform", "", "")
    },
    Layout {
        globals: &[("Configuration", "ReLease")],
        ..layout(
            "artifacts-configuration-in-odd-case",
            "<UseArtifactsOutput>true</UseArtifactsOutput>",
            "",
        )
    },
];

/// Global properties, each with its value.
type Globals = &'static [(&'static str, &'static str)];

/// Layouts whose project names its framework otherwise.
const FRAMEWORKS: &[(&str, &str, Globals)] = &[
    (
        "framework-in-capitals",
        "<TargetFramework>NET10.0</TargetFramework>",
        &[],
    ),
    (
        "two-frameworks",
        "<TargetFrameworks>net10.0;net8.0</TargetFrameworks>",
        &[("TargetFramework", "net8.0")],
    ),
];

/// The ways to name the generated file, each with the properties it needs.
const INCLUDES: &[(&str, &str, &str)] = &[
    ("path", "", "$(IntermediateOutputPath)Lexer.fs"),
    ("path-and-slash", "", "$(IntermediateOutputPath)\\Lexer.fs"),
    (
        "path-and-framework",
        "",
        "$(IntermediateOutputPath)$(TargetFramework)/Lexer.fs",
    ),
    // The project's own properties are set before the SDK sets the path, so
    // this folder is the project's.
    (
        "own-property",
        "<FsLexOutputFolder>$(IntermediateOutputPath)</FsLexOutputFolder>",
        "$(FsLexOutputFolder)Lexer.fs",
    ),
    (
        "written-out",
        "",
        "obj\\$(Configuration)\\$(TargetFramework)\\Lexer.fs",
    ),
    ("base", "", "$(BaseIntermediateOutputPath)Lexer.fs"),
    ("folder-the-package-sets", "", "$(PackagesFolder)Lexer.fs"),
];

/// Items whose files depend on how the folder's path is spelt, or that we can't
/// tell from its text.
const TEXT_USES: &[(&str, &str)] = &[
    (
        "if-spelt-as-written",
        "<Compile Include=\"W.fs\" Condition=\"'$(IntermediateOutputPath)' == 'obj\\Debug/net10.0/'\" />",
    ),
    (
        "if-spelt-with-slashes",
        "<Compile Include=\"W.fs\" Condition=\"'$(IntermediateOutputPath)' != 'obj/Debug/net10.0/'\" />",
    ),
    (
        "if-the-output-path-is-spelt-as-written",
        "<Compile Include=\"W.fs\" Condition=\"'$(OutputPath)' == 'bin\\Debug/net10.0/'\" />",
    ),
    (
        "if-a-copy-is-spelt-as-written",
        "<Compile Include=\"W.fs\" Condition=\"'$(Copied)' == 'obj\\Debug/net10.0/'\" />",
    ),
    (
        "if-a-path-made-on-the-spot-is-spelt-with-slashes",
        "<Compile Include=\"W.fs\" Condition=\"'obj\\$(Configuration.ToLowerInvariant())\\' == 'obj/debug/'\" />",
    ),
    (
        "if-more-than-it-is-set",
        "<Compile Include=\"W.fs\" Condition=\"'$(IntermediateOutputPath)$(NoSuch)' != ''\" />",
    ),
    // Only these two questions don't depend on the spelling, however they're joined.
    (
        "if-set-or-slashed",
        "<Compile Include=\"W.fs\" Condition=\"'' != '$(IntermediateOutputPath)' And \
         (!HasTrailingSlash('$(IntermediateOutputPath)') Or $(IntermediateOutputPath) != '')\" />",
    ),
    (
        "if-set-and-spelt-with-slashes",
        "<Compile Include=\"W.fs\" Condition=\"'$(IntermediateOutputPath)' != '' And \
         '$(IntermediateOutputPath)' == 'obj/Debug/net10.0/'\" />",
    ),
    (
        "length-of-a-path-through-it",
        "<Compile Include=\"W$(Through.Length).fs\" />",
    ),
    (
        "wildcard",
        "<Compile Include=\"$(IntermediateOutputPath)*.fs\" />",
    ),
    (
        "exclude",
        "<Compile Include=\"$(IntermediateOutputPath)A.fs\" Exclude=\"$(IntermediateOutputPath)A.fs\" />",
    ),
    (
        "exclude-the-same-file",
        "<Compile Include=\"$(IntermediateOutputPath)A.fs\" Exclude=\"obj/Debug/net10.0/A.fs\" />",
    ),
    (
        "exclude-another-file",
        "<Compile Include=\"$(IntermediateOutputPath)A.fs\" Exclude=\"Other.fs\" />",
    ),
    (
        "remove",
        "<Compile Include=\"$(IntermediateOutputPath)A.fs\" /><Compile Remove=\"$(IntermediateOutputPath)A.fs\" />",
    ),
    (
        "remove-by-a-lowered-name",
        "<Compile Include=\"debug.fs\" /><Compile Remove=\"$(Configuration.ToLowerInvariant()).fs\" />",
    ),
];

/// Properties set after the SDK's, in `Directory.Build.targets`, by how the
/// folder's path is spelt or by where it leads. `PackagesFolder` is set as
/// FsLexYacc 13 sets `FsLexOutputFolder`.
const WATCHERS: &str = "\
    <SpeltPlain Condition=\"'$(IntermediateOutputPath)' == 'obj/Debug/net10.0/'\">yes</SpeltPlain>\n\
    <NotSpeltPlain Condition=\"'$(IntermediateOutputPath)' != 'obj/Debug/net10.0/'\">yes</NotSpeltPlain>\n\
    <SpeltAsWritten Condition=\"'$(IntermediateOutputPath)' == 'obj\\Debug/net10.0/'\">yes</SpeltAsWritten>\n\
    <IsGen Condition=\"'$(IntermediateOutputPath)' == 'elsewhere/'\">yes</IsGen>\n\
    <HasPath Condition=\"'$(IntermediateOutputPath)' != ''\">yes</HasPath>\n\
    <Slashed Condition=\"HasTrailingSlash('$(IntermediateOutputPath)')\">yes</Slashed>\n\
    <Composed>x$(IntermediateOutputPath)y</Composed>\n\
    <Copied>$(IntermediateOutputPath)</Copied>\n\
    <Through>./$(IntermediateOutputPath)/gen</Through>\n\
    <Letters>$(IntermediateOutputPath.Length)</Letters>\n\
    <LettersThrough>$(Through.Length)</LettersThrough>\n\
    <PackagesFolder Condition=\"'$(IntermediateOutputPath)' != '' AND '$(PackagesFolder)' == ''\">$(IntermediateOutputPath)</PackagesFolder>\n\
    <AssemblyName Condition=\"'$(IntermediateOutputPath)' == 'obj\\Debug/net10.0/'\">Moved</AssemblyName>\n";

const NAMES: &[&str] = &[
    "IntermediateOutputPath",
    "OutputPath",
    "OutDir",
    "ArtifactsPath",
    "FsLexOutputFolder",
    "SpeltPlain",
    "NotSpeltPlain",
    "SpeltAsWritten",
    "IsGen",
    "HasPath",
    "Slashed",
    "Composed",
    "Copied",
    "Through",
    "Letters",
    "LettersThrough",
    "AssemblyName",
];

fn group(properties: &str) -> String {
    format!("<Project>\n  <PropertyGroup>{properties}</PropertyGroup>\n</Project>\n")
}

#[test]
fn a_generated_sources_path_is_msbuilds_wherever_the_build_starts() {
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let elsewhere = root.join("elsewhere");
    let full = root.join("full");
    std::fs::create_dir_all(&elsewhere).unwrap();
    for folder in ["obj", "bin", "gen"] {
        std::fs::create_dir_all(full.join(folder)).unwrap();
    }

    struct Case {
        name: String,
        project: PathBuf,
        xml: String,
        globals: Vec<(String, String)>,
    }
    let mut cases = Vec::new();
    let layouts = LAYOUTS
        .iter()
        .map(|l| (l.name, l.props, l.project, NET10, l.globals))
        .chain(
            FRAMEWORKS
                .iter()
                .map(|(name, framework, globals)| (*name, "", "", *framework, *globals)),
        );
    for (name, props, own, framework, extra) in layouts {
        let folder = root.join(name);
        let app = folder.join("app");
        for made in ["obj", "bin", "gen"] {
            std::fs::create_dir_all(app.join(made)).unwrap();
        }
        // For the wildcard to find.
        let made = app.join("obj/Debug/net10.0");
        std::fs::create_dir_all(&made).unwrap();
        std::fs::write(made.join("Made.fs"), "").unwrap();
        std::fs::write(folder.join("Directory.Build.props"), group(props)).unwrap();
        std::fs::write(folder.join("Directory.Build.targets"), group(WATCHERS)).unwrap();
        std::fs::write(folder.join("Directory.Packages.props"), group("")).unwrap();
        let mut globals: Vec<(String, String)> = Vec::new();
        for (key, value) in [("Configuration", "Debug"), ("Platform", "AnyCPU")] {
            if !extra.iter().any(|(given, _)| *given == key) {
                globals.push((key.to_string(), value.to_string()));
            }
        }
        globals.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        // Every way to name the file in the plain layout, and in the others the
        // two that turn on when the path is set.
        let includes = INCLUDES
            .iter()
            .filter(|(include, ..)| name == "plain" || ["path", "own-property"].contains(include))
            .map(|(include_name, needs, include)| {
                let item = format!("<Compile Include=\"{include}\" />");
                (*include_name, *needs, item)
            });
        let text_uses = TEXT_USES
            .iter()
            .filter(|_| name == "plain")
            .map(|(use_name, item)| (*use_name, "", (*item).to_string()));
        for (include_name, needs, item) in includes.chain(text_uses) {
            let project = app.join("App.fsproj");
            cases.push(Case {
                name: format!("{name} {include_name}"),
                project,
                xml: format!(
                    "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>{framework}{own}{needs}\
                     </PropertyGroup>\n  <ItemGroup>\n    {item}\n    \
                     <Compile Include=\"Program.fs\" />\n  </ItemGroup>\n</Project>\n"
                ),
                globals: globals.clone(),
            });
        }
    }

    let mut starts = [
        ("elsewhere", Oracle::spawn_in_dir(&elsewhere)),
        ("full", Oracle::spawn_in_dir(&full)),
    ];
    let names: Vec<String> = NAMES.iter().map(|n| (*n).to_string()).collect();
    let mut failures = Vec::new();
    let mut lines = Vec::new();
    for case in &cases {
        let (items, properties) = ours(&case.project, &case.xml, &case.globals);
        let mut theirs = None;
        let mut wrong: Vec<String> = Vec::new();
        for (start, oracle) in &mut starts {
            let listed: Vec<PathBuf> = oracle
                .items(&case.xml, &case.project, "Compile", &case.globals)
                .unwrap_or_else(|| panic!("MSBuild rejects {}:\n{}", case.name, case.xml))
                .iter()
                .map(PathBuf::from)
                .collect();
            if let Some(items) = &items
                && *items != listed
            {
                failures.push(format!(
                    "  {} from {start}: Compile is {listed:?}, and we say {items:?}",
                    case.name
                ));
            }
            let table = oracle
                .project(&case.xml, &names, Some(&case.project), &case.globals)
                .unwrap();
            for (name, value) in &properties {
                let theirs = table.get(name).map_or("", String::as_str);
                if value != theirs {
                    eprintln!(
                        "{} from {start}: $({name}) is {theirs:?}, and we say {value:?}",
                        case.name
                    );
                    if !wrong.contains(name) {
                        wrong.push(name.clone());
                    }
                }
            }
            theirs = Some(listed);
        }
        let first = theirs
            .and_then(|listed| listed.first().cloned())
            .expect("a Compile item");
        lines.push(format!(
            "{}\t{} at {} | texts we commit to: [{}]{}",
            case.name,
            if items.is_some() { "ours" } else { "DECLINED" },
            first
                .strip_prefix(root.join(case.name.split(' ').next().unwrap()))
                .unwrap_or(&first)
                .display(),
            properties
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(","),
            if wrong.is_empty() {
                String::new()
            } else {
                format!(" | WRONG, #993: [{}]", wrong.join(","))
            }
        ));
    }
    if std::env::var_os("BORZOI_GRID_REPORT").is_some() {
        for line in &lines {
            eprintln!("{line}");
        }
    }
    assert!(
        failures.is_empty(),
        "{} wrong claims:\n{}",
        failures.len(),
        failures.join("\n")
    );
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/manifests/generated_source_path_diff.txt"),
        &Manifest::from_entries(lines).expect("manifest entries"),
        &format!(
            "{UPDATE_ENV}=1 cargo test -p borzoi-msbuild --test all \
             generated_source_path_diff::a_generated_sources_path_is_msbuilds_wherever_the_build_starts"
        ),
    );
}

/// The `Compile` list we commit to, if we do, and the text of each of [`NAMES`]
/// that we commit to.
#[allow(clippy::type_complexity)]
fn ours(
    project: &Path,
    xml: &str,
    globals: &[(String, String)],
) -> (Option<Vec<PathBuf>>, Vec<(String, String)>) {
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
    let parsed = common::parse_fsproj_with_imports(
        &ProjectFile::buffer(project, xml).expect("a project path spelt as its full path"),
        &globals.iter().cloned().collect::<HashMap<_, _>>(),
        &common::oracle_environment(),
        Some(&resolver as &SdkResolver<'_>),
        Some(&glob_resolver::resolve),
    )
    .expect("the project parses");
    let items = (!parsed.items_uncertain).then(|| {
        parsed
            .items
            .iter()
            .map(|item| item.include.clone())
            .collect()
    });
    let properties = NAMES
        .iter()
        .filter_map(|name| match parsed.property(name) {
            PropertyRead::Value(value) => Some(((*name).to_string(), value)),
            PropertyRead::Unset => Some(((*name).to_string(), String::new())),
            PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => None,
        })
        .collect();
    (items, properties)
}

/// The package's two targets, as `build/FsLexYacc.targets` writes them, but that
/// each notes what it would make and makes nothing. The outputs that MSBuild
/// looks at are the `.fs` files up to version 12.1.0, and from 12.1.1 the
/// `.fsi` files too.
fn package_targets(signatures: bool) -> String {
    let target = |tool: &str| {
        let output =
            |extension: &str| format!("@({tool}->'$({tool}OutputFolder)%(Filename).{extension}')");
        let mut outputs = output("fs");
        if signatures {
            outputs = format!("{outputs};{}", output("fsi"));
        }
        format!(
            "  <Target Name=\"Call{tool}\" Inputs=\"@({tool})\" Outputs=\"{outputs}\"\n          \
             Condition=\"'@({tool})'!=''\" BeforeTargets=\"CoreCompile\">\n    \
             <WriteLinesToFile File=\"made.txt\" Lines=\"$({tool}OutputFolder)%({tool}.Filename).fs\" />\n  \
             </Target>\n"
        )
    };
    format!(
        "<Project>\n{}{}</Project>\n",
        target("FsLex"),
        target("FsYacc")
    )
}

/// Whether a generated file is there, and its age beside its grammar's.
const AGES: [(&str, Option<i64>); 4] = [
    ("missing", None),
    ("older", Some(-10)),
    ("as-old", Some(0)),
    ("newer", Some(10)),
];

/// What we say of a project's generated files.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Claim {
    /// Which of them a build makes again.
    Whole,
    /// Nothing, as we can't tell. We then take the files as they are.
    Nothing,
}

/// Where the project has its generated files put, and the folder that is.
const FOLDERS: [(&str, &str, &str); 4] = [
    ("beside", "", "."),
    ("relative", "obj\\made\\", "obj/made"),
    ("absolute", "$(MSBuildProjectDirectory)/made/", "made"),
    ("prefix", "made/of", "made"),
];

/// We say that a build generates a `Compile` item again exactly where the
/// package's targets, run by MSBuild, would make it.
#[test]
fn a_source_is_to_be_generated_when_the_packages_targets_would_make_it() {
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let versions = [("older", false), ("newer", true)];
    for (version, signatures) in versions {
        std::fs::write(
            root.join(format!("{version}.targets")),
            package_targets(signatures),
        )
        .unwrap();
    }
    let now = std::time::SystemTime::now() - std::time::Duration::from_secs(1000);
    let set_age = |file: &Path, seconds: i64| {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let time = if seconds < 0 {
            now - std::time::Duration::from_secs(seconds.unsigned_abs())
        } else {
            now + std::time::Duration::from_secs(seconds.unsigned_abs())
        };
        let made = std::fs::File::create(file).unwrap();
        made.set_modified(time).unwrap();
    };

    let mut projects = Vec::new();
    for (version, _) in versions {
        for (folder_name, folder, at) in FOLDERS {
            for (lexer_age, lexer) in AGES {
                for (parser_age, parser) in AGES {
                    let app =
                        root.join(format!("{version}-{folder_name}-{lexer_age}-{parser_age}"));
                    let out = app.join(at);
                    let prefix = if folder.ends_with("of") { "of" } else { "" };
                    set_age(&app.join("src/Lexer.fsl"), 0);
                    set_age(&app.join("Parser.fsy"), 0);
                    // Each signature is as new as its source is old.
                    for (name, age) in [("Lexer", lexer), ("Parser", parser)] {
                        if let Some(age) = age {
                            set_age(&out.join(format!("{prefix}{name}.fs")), age);
                            set_age(&out.join(format!("{prefix}{name}.fsi")), -age);
                        }
                    }
                    let xml = format!(
                        "<Project>\n  <PropertyGroup>\n    \
                         <FsLexOutputFolder>{folder}</FsLexOutputFolder>\n    \
                         <FsYaccOutputFolder>{folder}</FsYaccOutputFolder>\n  </PropertyGroup>\n  \
                         <ItemGroup>\n    <FsLex Include=\"src\\Lexer.fsl\" />\n    \
                         <FsYacc Include=\"Parser.fsy\" />\n    \
                         <Compile Include=\"$(FsYaccOutputFolder)Parser.fsi\" />\n    \
                         <Compile Include=\"$(FsYaccOutputFolder)Parser.fs\" />\n    \
                         <Compile Include=\"$(FsLexOutputFolder)Lexer.fs\" />\n    \
                         <Compile Include=\"Program.fs\" />\n  </ItemGroup>\n  \
                         <Import Project=\"{}\" />\n  <Target Name=\"CoreCompile\" />\n</Project>\n",
                        root.join(format!("{version}.targets")).display()
                    );
                    let project = app.join("App.proj");
                    std::fs::write(&project, &xml).unwrap();
                    projects.push((project, xml, Claim::Whole));
                }
            }
        }
    }

    // Shapes that the grid doesn't have, each of one lexer.
    let link = |at: &Path, to: &str| {
        std::os::unix::fs::symlink(to, at.join("Lexer.fsl")).unwrap();
    };
    let has_targets = format!(
        "<Import Project=\"{}\" />",
        root.join("older.targets").display()
    );
    let plain = "<FsLex Include=\"Lexer.fsl\" /><Compile Include=\"Lexer.fs\" />";
    let two = "<FsLex Include=\"a/Lexer.fsl;b/Lexer.fsl\" /><Compile Include=\"Lexer.fs\" />";
    let updated = "<FsLex Include=\"Lexer.fsl\" /><Compile Include=\"Lexer.fs\" />\
                   <FsLex Update=\"Lexer.fsl\"><OtherFlags>--unicode</OtherFlags></FsLex>";
    let excluding =
        "<FsLex Include=\"Lexer.fsl\" Exclude=\"bin/**\" /><Compile Include=\"Lexer.fs\" />";
    // We can't read the condition, which holds.
    let unread = "Condition=\"$([System.DateTime]::Now.Year) &gt; 2000\"";
    let in_doubt = format!(
        "<PropertyGroup><Lexes>yes</Lexes><Lexes {unread}>no</Lexes></PropertyGroup>{has_targets}"
    );
    let gated = "<FsLex Include=\"Lexer.fsl\" Condition=\"'$(Lexes)' == 'yes'\" />\
                 <Compile Include=\"Lexer.fs\" />";
    let folder_in_doubt = format!(
        "<PropertyGroup><FsLexOutputFolder>./</FsLexOutputFolder>\
         <FsLexOutputFolder {unread}>made/</FsLexOutputFolder></PropertyGroup>{has_targets}"
    );
    // We decline, as we do wherever an item's name is lowered.
    let lowered = "<FsLex Include=\"$(MSBuildProjectName.ToLowerInvariant()).fsl\" />\
                   <Compile Include=\"app.fs\" />";
    // Targets that aren't the package's, by name or by what they do.
    let no_package = |name: &str| format!("<Target Name=\"{name}\" />");
    let (other_target, padded) = (no_package("Say%20Hello"), no_package(" CallFsLex "));
    let overridden = format!("{has_targets}{}", no_package("CallFsLex"));
    let overridden_by_an_escape = format!("{has_targets}{}", no_package("Call%46sLex"));
    let padded_beside_it = format!("{has_targets}{padded}");
    let altered = |name: &str, from: &str, to: &str| {
        let targets = package_targets(false);
        assert!(targets.contains(from));
        let file = root.join(format!("{name}.targets"));
        std::fs::write(&file, targets.replace(from, to)).unwrap();
        format!("<Import Project=\"{}\" />", file.display())
    };
    let unhooked = altered("unhooked", " BeforeTargets=\"CoreCompile\"", "");
    let switched_off = altered("switched-off", "'@(FsLex)'!=''", "'$(NoSuch)'!=''");
    let other_inputs = altered("other-inputs", "Inputs=\"@(FsLex)\"", "Inputs=\"Lexer.fs\"");
    let in_folder = |folder: &str| {
        format!(
            "<PropertyGroup><FsLexOutputFolder>{folder}</FsLexOutputFolder></PropertyGroup>{has_targets}"
        )
    };
    let (escaped_folder, hidden) = (
        in_folder("made%5c"),
        format!("{has_targets}<Import Project=\"$([System.String]::Copy('hidden.props'))\" />"),
    );
    // The build makes `made\Lexer.fs`, and this names `made%5cLexer.fs`.
    let into_made = "<FsLex Include=\"Lexer.fsl\" /><Compile Include=\"made%255cLexer.fs\" />";
    let escaped = "<FsLex Include=\"Lexer%5cx.fsl\" /><Compile Include=\"x.fs\" />";
    let removed = "<FsLex Include=\"Lexer.fsl\" /><Compile Include=\"Lexer.fs\" />\
                   <Compile Remove=\"Lexer.fs\" /><Compile Include=\"Other.fs\" />";
    let not_compiled = "<FsLex Include=\"Lexer.fsl\" /><Compile Include=\"Other.fs\" />";
    let older: Prepare<'_> = &|app| {
        set_age(&app.join("Lexer.fs"), 0);
        set_age(&app.join("Lexer.fsl"), 10);
    };
    let nameless = "<FsLex Include=\".fsl\" /><Compile Include=\".fs\" />";
    type Prepare<'a> = &'a dyn Fn(&Path);
    let odd: [(&str, &str, &str, Claim, Prepare<'_>); 27] = [
        (
            "two-second-newer",
            two,
            &has_targets,
            Claim::Whole,
            &|app| {
                set_age(&app.join("a/Lexer.fsl"), 0);
                set_age(&app.join("Lexer.fs"), 10);
                set_age(&app.join("b/Lexer.fsl"), 20);
            },
        ),
        ("two-older", two, &has_targets, Claim::Whole, &|app| {
            set_age(&app.join("a/Lexer.fsl"), 0);
            set_age(&app.join("b/Lexer.fsl"), 5);
            set_age(&app.join("Lexer.fs"), 10);
        }),
        ("nameless", nameless, &has_targets, Claim::Whole, &|app| {
            set_age(&app.join(".fs"), 0);
            set_age(&app.join(".fsl"), 10);
        }),
        ("without-the-targets", plain, "", Claim::Whole, &|app| {
            set_age(&app.join("Lexer.fs"), 0);
            set_age(&app.join("Lexer.fsl"), 10);
        }),
        ("one-tick", plain, &has_targets, Claim::Whole, &|app| {
            set_age(&app.join("Lexer.fs"), 0);
            set_age(&app.join("Lexer.fsl"), 0);
            let grammar = std::fs::File::create(app.join("Lexer.fsl")).unwrap();
            let whole = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
            grammar
                .set_modified(whole + std::time::Duration::from_nanos(50))
                .unwrap();
            let made = std::fs::File::create(app.join("Lexer.fs")).unwrap();
            made.set_modified(whole).unwrap();
        }),
        // MSBuild goes by the link's time, which is now.
        ("new-link", plain, &has_targets, Claim::Nothing, &|app| {
            set_age(&app.join("real.fsl"), 0);
            set_age(&app.join("Lexer.fs"), 10);
            link(app, "real.fsl");
        }),
        ("old-link", plain, &has_targets, Claim::Nothing, &|app| {
            set_age(&app.join("real.fsl"), 9_000);
            set_age(&app.join("Lexer.fs"), 5_000);
            link(app, "real.fsl");
        }),
        ("updated", updated, &has_targets, Claim::Nothing, &|app| {
            set_age(&app.join("Lexer.fs"), 0);
            set_age(&app.join("Lexer.fsl"), 10);
        }),
        (
            "excluding",
            excluding,
            &has_targets,
            Claim::Nothing,
            &|app| {
                set_age(&app.join("Lexer.fsl"), 0);
                set_age(&app.join("Lexer.fs"), 10);
            },
        ),
        ("lowered", lowered, &has_targets, Claim::Nothing, &|app| {
            set_age(&app.join("app.fs"), 0);
            set_age(&app.join("app.fsl"), 10);
        }),
        ("other-target", plain, &other_target, Claim::Whole, older),
        ("padded-target", plain, &padded, Claim::Whole, older),
        ("overridden", plain, &overridden, Claim::Whole, older),
        (
            "overridden-by-an-escape",
            plain,
            &overridden_by_an_escape,
            Claim::Whole,
            older,
        ),
        (
            "padded-beside-it",
            plain,
            &padded_beside_it,
            Claim::Whole,
            older,
        ),
        ("unhooked", plain, &unhooked, Claim::Whole, older),
        ("switched-off", plain, &switched_off, Claim::Whole, older),
        ("other-inputs", plain, &other_inputs, Claim::Whole, older),
        (
            "not-compiled",
            not_compiled,
            &has_targets,
            Claim::Whole,
            older,
        ),
        ("hidden-folder", plain, &hidden, Claim::Nothing, &|app| {
            older(app);
            std::fs::write(
                app.join("hidden.props"),
                group("<FsLexOutputFolder>elsewhere/</FsLexOutputFolder>"),
            )
            .unwrap();
        }),
        (
            "escaped-folder",
            into_made,
            &escaped_folder,
            Claim::Nothing,
            &|app| {
                set_age(&app.join("made%5cLexer.fs"), 0);
                set_age(&app.join("Lexer.fsl"), 10);
            },
        ),
        (
            "escaped-grammar",
            escaped,
            &has_targets,
            Claim::Nothing,
            &|app| {
                set_age(&app.join("x.fs"), 0);
                set_age(&app.join("Lexer/x.fsl"), 10);
                set_age(&app.join("Lexer\\x.fsl"), 10);
            },
        ),
        ("removed", removed, &has_targets, Claim::Nothing, older),
        (
            "only-the-folder",
            "<Compile Include=\"Lexer.fs\" />",
            &has_targets,
            Claim::Whole,
            older,
        ),
        ("item-in-doubt", gated, &in_doubt, Claim::Nothing, &|app| {
            set_age(&app.join("Lexer.fs"), 0);
            set_age(&app.join("Lexer.fsl"), 10);
        }),
        (
            "folder-in-doubt",
            plain,
            &folder_in_doubt,
            Claim::Nothing,
            &|app| {
                set_age(&app.join("Lexer.fs"), 0);
                set_age(&app.join("Lexer.fsl"), 10);
            },
        ),
        (
            "no-items",
            "<Compile Include=\"Lexer.fs\" />",
            &has_targets,
            Claim::Whole,
            &|app| {
                set_age(&app.join("Lexer.fs"), 0);
            },
        ),
    ];
    for (name, items, import, claim, prepare) in odd {
        let app = root.join(format!("odd-{name}"));
        std::fs::create_dir(&app).unwrap();
        prepare(&app);
        let xml = format!(
            "<Project><ItemGroup>{items}</ItemGroup>{import}<Target Name=\"CoreCompile\" /></Project>"
        );
        let project = app.join("App.proj");
        std::fs::write(&project, &xml).unwrap();
        projects.push((project, xml, claim));
    }
    std::fs::write(
        root.join("all.proj"),
        "<Project>\n  <ItemGroup><App Include=\"*/App.proj\" /></ItemGroup>\n  <Target Name=\"All\">\n    \
         <MSBuild Projects=\"@(App)\" Targets=\"CoreCompile\" />\n  </Target>\n</Project>\n",
    )
    .unwrap();
    let mut cmd = std::process::Command::new("dotnet");
    cmd.current_dir(&root)
        .args(["msbuild", "all.proj", "-nologo", "-v:q", "-t:All"]);
    common::scrub_oracle_env(&mut cmd);
    borzoi_oracle_harness::BoundedCommand::new(cmd).run_ok(format_args!(
        "run FsLexYacc's targets under {}",
        root.display()
    ));

    let mut generated = 0;
    for (project, xml, claim) in &projects {
        let app = project.parent().unwrap();
        let mut made: std::collections::BTreeSet<PathBuf> =
            host_fs::read_to_string(app.join("made.txt"))
                .unwrap_or_default()
                .lines()
                .map(|line| app.join(line.replace('\\', "/")))
                .collect();
        let parsed = common::parse_fsproj_with_imports(
            &ProjectFile::buffer(project, xml).unwrap(),
            &HashMap::new(),
            &common::oracle_environment(),
            None,
            Some(&glob_resolver::resolve),
        )
        .expect("the project parses");
        let odd = app
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("odd-");
        assert!(odd || !parsed.items_uncertain, "{xml}");
        let ours: std::collections::BTreeSet<PathBuf> = parsed
            .sources_to_generate
            .iter()
            .map(|source| {
                let there = host_fs::metadata(&source.file).is_ok();
                assert_eq!(source.missing, !there, "{source:?}");
                match source.file.extension() {
                    Some(signature) if signature == "fsi" => source.file.with_extension("fs"),
                    _ => source.file.clone(),
                }
            })
            .collect();
        match claim {
            Claim::Whole => {
                // What the project doesn't compile, we don't mention.
                made.retain(|file| parsed.items.iter().any(|item| item.include == *file));
                assert_eq!(ours, made, "{}", project.display());
            }
            Claim::Nothing => assert!(ours.is_empty(), "{}: {ours:?}", project.display()),
        }
        if !odd {
            generated += ours.len();
        }
    }
    // Of each four ages, the older package makes two again. The newer one makes
    // three, as it does so for an old signature too.
    assert_eq!(generated, 64 + 96);
}

/// We say nothing of a project's generated files where the environment holds two
/// spellings of the folder's name, as MSBuild takes one of them and we don't know
/// which; nor where we aren't to look at the disk.
#[test]
fn a_source_is_not_claimed_without_its_folder_or_the_disk() {
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    std::fs::write(root.join("Lexer.fsl"), "").unwrap();
    let targets = package_targets(false);
    let xml = targets.replace(
        "<Project>",
        "<Project><ItemGroup><FsLex Include=\"Lexer.fsl\" /><Compile Include=\"Lexer.fs\" /></ItemGroup>",
    );
    let project = root.join("App.proj");
    let file = ProjectFile::buffer(&project, &xml).unwrap();
    let claims = |names: &[&str]| {
        let mut environment = common::oracle_environment();
        environment.extend(names.iter().map(|n| (n.to_string(), format!("{n}/"))));
        let parsed = common::parse_fsproj_with_imports(
            &file,
            &HashMap::new(),
            &environment,
            None,
            Some(&glob_resolver::resolve),
        )
        .expect("the project parses");
        assert!(!parsed.items_uncertain);
        parsed.sources_to_generate.len()
    };
    assert_eq!(claims(&[]), 1);
    assert_eq!(claims(&["FsLexOutputFolder", "FSLEXOUTPUTFOLDER"]), 0);
    let without_the_disk =
        borzoi_msbuild::parse_fsproj(&file, &HashMap::new(), &common::oracle_environment())
            .expect("the project parses");
    assert_eq!(without_the_disk.sources_to_generate, []);
}

/// A file system that ignores case takes `lexer.fs` for the `Lexer.fs` that FsLex
/// makes, so we ask it. Here the two are links to one file, as good as that.
#[test]
fn a_source_in_another_case_is_generated_if_its_one_file() {
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    std::fs::write(root.join("case"), "").unwrap();
    let ignores_case = host_fs::metadata(root.join("CASE")).is_ok();
    let time = |seconds: u64| std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    let write = |file: &Path, seconds: u64| {
        let made = std::fs::File::create(file).unwrap();
        made.set_modified(time(1_700_000_000 + seconds)).unwrap();
    };
    for (name, generated, compiled, claimed) in [
        ("one-file", true, Some(true), true),
        ("two-files", true, Some(false), ignores_case),
        ("only-the-generated", true, None, ignores_case),
        ("only-the-compiled", false, Some(false), ignores_case),
        ("neither", false, None, true),
    ] {
        let app = root.join(name);
        std::fs::create_dir(&app).unwrap();
        write(&app.join("Lexer.fsl"), 10);
        if generated {
            write(&app.join("Lexer.fs"), 0);
        }
        match compiled {
            Some(true) if !ignores_case => {
                std::fs::hard_link(app.join("Lexer.fs"), app.join("lexer.fs")).unwrap();
            }
            Some(_) => write(&app.join("lexer.fs"), 0),
            None => {}
        }
        let xml = package_targets(false).replace(
            "<Project>",
            "<Project><ItemGroup><FsLex Include=\"Lexer.fsl\" /><Compile Include=\"lexer.fs\" /></ItemGroup>",
        );
        let parsed = common::parse_fsproj_with_imports(
            &ProjectFile::buffer(&app.join("App.proj"), &xml).unwrap(),
            &HashMap::new(),
            &common::oracle_environment(),
            None,
            Some(&glob_resolver::resolve),
        )
        .expect("the project parses");
        assert!(!parsed.items_uncertain);
        assert_eq!(!parsed.sources_to_generate.is_empty(), claimed, "{name}");
    }
}

/// Two starts can give a symbol different texts where a path is in it, so we
/// commit to none that is made of one.
#[test]
fn a_symbol_made_of_a_lowered_path_is_not_claimed() {
    let tmp = TempDir::new().unwrap();
    let root = host_fs::canonicalize(tmp.path()).unwrap();
    let elsewhere = root.join("elsewhere");
    let app = root.join("app");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(app.join("obj")).unwrap();
    let project = app.join("App.proj");
    let mut starts = [Oracle::spawn_in_dir(&elsewhere), Oracle::spawn_in_dir(&app)];
    let lowered = "obj\\$(Configuration.ToLowerInvariant())\\";
    let symbols = |value: &str| format!("<DefineConstants>{value}</DefineConstants>");
    let folder = format!("<Folder>{lowered}</Folder>");
    for (properties, moves, claimed) in [
        (symbols(lowered), true, false),
        (
            folder.clone() + &symbols("$(Folder);$(DefineConstants)"),
            true,
            false,
        ),
        (
            folder.clone() + &symbols("$(DefineConstants);$(Folder)"),
            true,
            false,
        ),
        (
            folder.clone()
                + &symbols("$(DefineConstants);A")
                + &symbols("$(DefineConstants);$(Folder)"),
            true,
            false,
        ),
        (folder + &symbols("$(DefineConstants);A"), false, true),
        (symbols("NET;$(Configuration)"), false, true),
    ] {
        let value = &properties;
        let xml = format!(
            "<Project><PropertyGroup><Configuration>Debug</Configuration>{properties}\
             </PropertyGroup></Project>"
        );
        let [first, second] = starts.each_mut().map(|oracle| {
            let names = ["DefineConstants".to_string()];
            let table = oracle.project(&xml, &names, Some(&project), &[]).unwrap();
            table["DefineConstants"].clone()
        });
        assert_eq!(first != second, moves, "{value}: {first} and {second}");
        let parsed = common::parse_fsproj_with_imports(
            &ProjectFile::buffer(&project, &xml).unwrap(),
            &HashMap::new(),
            &common::oracle_environment(),
            None,
            None,
        )
        .expect("the project parses");
        match parsed.define_constants() {
            borzoi_verdict::Verdict::Certain(symbols) => {
                assert!(claimed, "{value}: {symbols:?}");
                assert_eq!(symbols.join(";"), first.trim_matches(';'));
            }
            borzoi_verdict::Verdict::Unknown(_) => assert!(!claimed, "{value}"),
        }
    }
}
