//! Compare the Compile items of web projects with MSBuild's, on every SDK in
//! the devshell.
//!
//! The web SDK takes files out of the Compile items twice: everything under
//! `wwwroot`, and the tooling files it keeps under `Properties`. Both happen in
//! its props, before the items that the project lists itself. So they can
//! only affect a file that `Directory.Build.props` or a package adds, and a
//! source file under `wwwroot` that the project lists is compiled.
//!
//! The cases cross the SDK that the project uses, what `Directory.Build.props`
//! adds, and what the project lists or removes. If every `Remove` comes before
//! all the items, our list must be MSBuild's. Otherwise we must say that we
//! aren't sure ([`Case::exact`]).
//!
//! [`the_sdks_remove_no_other_compile_items`] checks that these two are the
//! only times that an SDK takes Compile items away before the build starts.

use crate::common;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

use borzoi_msbuild::document::{
    attribute, element_name, every_child, every_descendant, parse, text,
};
use borzoi_msbuild::observed::{Observer, host_fs};
use borzoi_msbuild::test_support::unescape;
use borzoi_msbuild::{
    ItemKind, ProjectFile, RollForward, SdkResolver, SdkVersion, VersionSpec, glob_resolver,
    resolve_sdk, workloads,
};
use borzoi_oracle_harness::BoundedCommand;

/// Every SDK in the devshell: its version, and the root of its .NET install.
fn sdks() -> Vec<(String, PathBuf)> {
    let mut sdks = BTreeMap::new();
    for var in [
        "DOTNET_ROOT",
        "BORZOI_DOTNET_ROOT_SDK8",
        "BORZOI_DOTNET_ROOT_SDK8_1XX",
        "BORZOI_DOTNET_ROOT_SDK11",
        "BORZOI_DOTNET_ROOT_SDK11_RELEASE",
    ] {
        let root = std::env::var_os(var)
            .map(PathBuf::from)
            .unwrap_or_else(|| panic!("{var} is not set; run under nix develop"));
        for entry in host_fs::read_dir(root.join("sdk")).expect("list the SDKs") {
            let entry = entry.expect("an SDK directory");
            if host_fs::metadata(entry.path().join("MSBuild.dll")).is_ok() {
                let version = entry.file_name().to_string_lossy().into_owned();
                sdks.entry(version).or_insert_with(|| root.clone());
            }
        }
    }
    sdks.into_iter().collect()
}

/// The files beside every project.
const FILES: &[&str] = &[
    "Program.fs",
    "Shared.fs",
    "wwwroot/site.js",
    "wwwroot/Script.fs",
    "wwwroot/deep/Other.fs",
    "wwwroot2/Near.fs",
    "Properties/launchSettings.json",
    "Properties/PublishProfiles/P.fs",
    "Properties/AssemblyInfo.fs",
];

/// What `Directory.Build.props` adds before the web SDK's props run.
const EARLY: &[&str] = &[
    "",
    r#"<Compile Include="Shared.fs" />"#,
    r#"<Compile Include="wwwroot/Script.fs" />"#,
    r#"<Compile Include="wwwroot\deep\Other.fs;WWWROOT/Script.fs;wwwroot2/Near.fs" />"#,
    r#"<Compile Include="Sub/../wwwroot/Script.fs;Shared.fs" />"#,
    r#"<CompileBefore Include="wwwroot/Script.fs" />"#,
    r#"<Compile Include="Properties/PublishProfiles/P.fs" />"#,
    r#"<Compile Include="Properties/AssemblyInfo.fs" />"#,
    r#"<Compile Include="wwwroot/**/*.fs" />"#,
];

/// What the project itself says about its Compile items.
const OWN: &[&str] = &[
    r#"<Compile Include="Program.fs" />"#,
    r#"<Compile Include="wwwroot/Script.fs" /><Compile Include="Program.fs" />"#,
    r#"<Compile Include="Shared.fs;Program.fs" /><Compile Remove="shared.fs" />"#,
    r#"<Compile Include="wwwroot/Script.fs;wwwroot2/Near.fs;Program.fs" /><Compile Remove="wwwroot\**" />"#,
    r#"<Compile Include="Shared.fs;Program.fs" /><Compile Remove="**/S*.fs" />"#,
    r#"<Compile Include="Shared.fs;Program.fs" /><Compile Remove="@(Compile)" /><Compile Include="Program.fs" />"#,
];

/// The SDKs that a project can name. The last two include the web SDK's rule
/// for `wwwroot` but not the one for `Properties`.
const PROJECT_SDKS: &[&str] = &[
    "Microsoft.NET.Sdk.Web",
    "Microsoft.NET.Sdk",
    "Microsoft.NET.Sdk.Razor",
    "Microsoft.NET.Sdk.BlazorWebAssembly",
];

/// Our Compile and CompileBefore items, in order, or why we aren't sure.
fn ours(root: &Path, version: &str, project: &Path, xml: &str) -> Result<Vec<String>, String> {
    let (user_dotnet_root, overrides_present) = common::workload_env_from_process();
    let pinned = VersionSpec::with_version(
        SdkVersion::parse(version).expect("an installed SDK's version parses"),
        RollForward::Disable,
        true,
    );
    let sdk = |name: &str, observer: &Observer| {
        resolve_sdk(
            root,
            None,
            name,
            Some(&pinned),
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
        &HashMap::new(),
        &common::oracle_environment(),
        Some(&sdk as &SdkResolver<'_>),
        Some(&glob_resolver::resolve),
    )
    .expect("well-formed XML parses");
    if parsed.items_uncertain {
        return Err(format!(
            "{:?} {:?}",
            parsed.compile_condition_uncertainties.first(),
            parsed.compile_item_uncertainties.first()
        ));
    }
    let of = |kind: ItemKind| {
        parsed
            .items
            .iter()
            .filter(move |item| item.kind == kind)
            .map(|item| item.include.to_string_lossy().into_owned())
    };
    Ok(of(ItemKind::CompileBefore)
        .chain(of(ItemKind::Compile))
        .collect())
}

/// One project: the SDK it names, what is added early, and what it lists.
struct Case {
    name: String,
    project: PathBuf,
    xml: String,
    /// Whether we must know the list, or must say that we don't. We know it if
    /// no `Remove` comes after an item. Only the plain SDK has none of its own.
    exact: bool,
}

/// Lay every case out under `root`. The web SDK gets everything that can be
/// added early beside a plain list, and every list beside the first two of
/// those. The other SDKs only need to show that they agree.
fn lay_out(root: &Path) -> Vec<Case> {
    let mut cases = Vec::new();
    for project_sdk in PROJECT_SDKS {
        for (i, early) in EARLY.iter().enumerate() {
            for (j, own) in OWN.iter().enumerate() {
                let web = *project_sdk == "Microsoft.NET.Sdk.Web";
                if !(web && (i < 2 || j == 0) || i < 2 && j == 1) {
                    continue;
                }
                let dir = root.join(cases.len().to_string());
                for file in FILES {
                    let path = dir.join(file);
                    std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir");
                    std::fs::write(&path, "module M\n").expect("write");
                }
                let write = |file: &str, contents: String| {
                    std::fs::write(dir.join(file), contents).expect("write");
                };
                write(
                    "Directory.Build.props",
                    format!("<Project><ItemGroup>{early}</ItemGroup></Project>"),
                );
                write(
                    "Directory.Build.targets",
                    "<Project><Target Name=\"Report\"><WriteLinesToFile File=\"items.txt\" \
                     Overwrite=\"true\" Lines=\"@(CompileBefore->'%(FullPath)');\
                     @(Compile->'%(FullPath)')\" /></Target></Project>"
                        .to_owned(),
                );
                let xml = format!(
                    "<Project Sdk=\"{project_sdk}\"><PropertyGroup>\
                     <TargetFramework>net8.0</TargetFramework></PropertyGroup>\
                     <ItemGroup>{own}</ItemGroup></Project>"
                );
                write("App.fsproj", xml.clone());
                cases.push(Case {
                    name: format!("{project_sdk}: {early} then {own}"),
                    project: dir.join("App.fsproj"),
                    xml,
                    exact: (early.is_empty() || *project_sdk == "Microsoft.NET.Sdk")
                        && !own.contains("Remove"),
                });
            }
        }
    }
    cases
}

/// MSBuild's Compile items for every case, CompileBefore first: one run of the
/// SDK's own MSBuild, which has each project write its items to a file.
fn msbuild_items(root: &Path, version: &str, dir: &Path, cases: &[Case]) -> Vec<Vec<String>> {
    let all = dir.join("All.proj");
    let projects: String = cases
        .iter()
        .map(|case| format!("<Case Include=\"{}\" />", case.project.display()))
        .collect();
    std::fs::write(
        &all,
        format!(
            "<Project><ItemGroup>{projects}</ItemGroup><Target Name=\"All\">\
             <MSBuild Projects=\"@(Case)\" Targets=\"Report\" /></Target></Project>"
        ),
    )
    .expect("write the project of all cases");
    let mut command = Command::new(root.join("dotnet"));
    command.current_dir(dir);
    common::scrub_oracle_env(&mut command);
    command
        .env("DOTNET_ROOT", root)
        .arg("exec")
        .arg(root.join("sdk").join(version).join("dotnet.dll"))
        .args(["msbuild", "-nologo", "-nodeReuse:false", "-v:q"])
        .arg(&all);
    BoundedCommand::new(command).run_ok(format_args!("SDK {version} evaluates the cases"));
    cases
        .iter()
        .map(|case| {
            host_fs::read_to_string(case.project.with_file_name("items.txt"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        })
        .collect()
}

#[test]
fn web_projects_compile_what_msbuild_compiles() {
    let sdks = sdks();
    assert!(sdks.len() >= 6, "the devshell's SDKs: {sdks:?}");
    let run = |(version, root): &(String, PathBuf)| -> (Vec<String>, usize, usize) {
        let tmp = tempfile::TempDir::new().expect("a temporary directory");
        let dir = host_fs::canonicalize(tmp.path()).expect("canonicalize");
        let cases = lay_out(&dir);
        let theirs = msbuild_items(root, version, &dir, &cases);
        let (mut failures, mut exact, mut unsure) = (Vec::new(), 0, 0);
        for (case, theirs) in cases.iter().zip(theirs) {
            let name = format!("SDK {version}, {}", case.name);
            match ours(root, version, &case.project, &case.xml) {
                Ok(ours) if ours == theirs => {
                    exact += 1;
                    if !case.exact {
                        failures.push(format!("{name}: we're sure now, so say so here"));
                    }
                }
                Ok(ours) => {
                    failures.push(format!("{name}:\n  ours    {ours:?}\n  MSBuild {theirs:?}"))
                }
                Err(why) => {
                    unsure += 1;
                    if case.exact {
                        failures.push(format!("{name}: we aren't sure: {why}"));
                    }
                }
            }
        }
        (failures, exact, unsure)
    };
    let results: Vec<_> = std::thread::scope(|scope| {
        let runs: Vec<_> = sdks.iter().map(|sdk| scope.spawn(|| run(sdk))).collect();
        runs.into_iter()
            .map(|run| run.join().expect("an SDK's cases run"))
            .collect()
    });
    let failures: Vec<&String> = results.iter().flat_map(|(f, _, _)| f).collect();
    for ((version, _), (_, exact, unsure)) in sdks.iter().zip(&results) {
        eprintln!("web compile items: SDK {version}: {exact} exact, {unsure} unsure");
    }
    let shown: Vec<&str> = failures.iter().take(12).map(|f| f.as_str()).collect();
    assert!(
        failures.is_empty(),
        "{} wrong:\n{}",
        failures.len(),
        shown.join("\n")
    );
}

/// Show `look` every element of every `.props` and `.targets` file in each SDK.
///
/// A file that we can't read or parse fails the test, and so does a change in
/// how many files there are: one that's left out might hold what we look for.
fn for_every_element_in_the_sdks(mut look: impl FnMut(roxmltree::Node<'_, '_>)) {
    let mut counts = Vec::new();
    for (version, root) in sdks() {
        let mut names = Vec::new();
        let mut work = vec![root.join("sdk").join(&version)];
        while let Some(dir) = work.pop() {
            for entry in host_fs::read_dir(&dir).expect("list an SDK's directory") {
                let path = entry.expect("an entry").path();
                let metadata = host_fs::metadata(&path)
                    .unwrap_or_else(|e| panic!("look at {}: {e}", path.display()));
                if metadata.is_dir() {
                    work.push(path);
                    continue;
                }
                // The F# targets are called `Microsoft.FSharp.Targets`.
                if !path.extension().is_some_and(|e| {
                    ["props", "targets"]
                        .iter()
                        .any(|x| e.eq_ignore_ascii_case(x))
                }) {
                    continue;
                }
                let text = host_fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
                let document = parse(text.trim_start_matches('\u{feff}'))
                    .unwrap_or_else(|e| panic!("parse {}: {e:?}", path.display()));
                names.push(path.file_name().unwrap().to_string_lossy().into_owned());
                every_descendant(document.root_element())
                    .filter(|n| n.is_element())
                    .for_each(&mut look);
            }
        }
        for file in [
            "Microsoft.FSharp.Targets",
            "Microsoft.FSharp.NetSdk.props",
            "Microsoft.NET.Sdk.Web.DefaultItems.props",
            "Microsoft.Common.CurrentVersion.targets",
        ] {
            assert!(
                names.iter().any(|name| name == file),
                "SDK {version} has no {file}"
            );
        }
        counts.push((version, names.len()));
    }
    let counts: Vec<(&str, usize)> = counts.iter().map(|(v, n)| (v.as_str(), *n)).collect();
    assert_eq!(counts, FILES_IN_EACH_SDK);
}

fn in_target(element: roxmltree::Node<'_, '_>) -> bool {
    element
        .ancestors()
        .any(|a| a.is_element() && element_name(a) == "Target")
}

/// Outside their targets, the SDKs take Compile items away in these two ways
/// alone. What a target does happens during the build, and the documentation
/// of `ParsedProject::items_uncertain` says what we make of that.
#[test]
fn the_sdks_remove_no_other_compile_items() {
    let mut found = BTreeSet::new();
    for_every_element_in_the_sdks(|item| {
        let name = element_name(item).to_ascii_lowercase();
        if name.starts_with("compile")
            && !in_target(item)
            && let Some(remove) = attribute(item, "Remove")
        {
            found.insert(format!("{} {remove}", element_name(item)));
        }
    });
    let found: Vec<&str> = found.iter().map(String::as_str).collect();
    assert_eq!(
        found,
        ["Compile @(_WebToolingArtifacts)", "Compile wwwroot\\**"]
    );
}

/// How many `.props` and `.targets` files each SDK in the devshell has. A new
/// SDK there needs a new number.
const FILES_IN_EACH_SDK: &[(&str, usize)] = &[
    ("10.0.112", 251),
    ("10.0.401", 252),
    ("11.0.100", 255),
    ("11.0.100-rc.1.26425.128", 252),
    ("8.0.131", 232),
    ("8.0.425", 244),
];

/// What the SDKs say about the global properties that a reference is built
/// without: the default that the evaluator takes for harmless, and the
/// property that MSBuild puts straight behind it. That one is written in a
/// target, and starts with a separator.
#[test]
fn the_sdks_take_no_other_global_property_from_references() {
    let mut found = BTreeSet::new();
    for_every_element_in_the_sdks(|element| {
        // MSBuild ignores case in all of these names, and decodes escapes in
        // those of an output.
        let output = |of: &str| unescape(&attribute(element, of).unwrap_or_default());
        let mut names = [
            element_name(element).to_owned(),
            output("PropertyName"),
            output("ItemName"),
        ]
        .into_iter()
        .chain(element.attributes().map(|a| a.name().to_owned()));
        let ours = |name: String| {
            [
                "GlobalPropertiesToRemove",
                "_GlobalPropertiesToRemoveFromProjectReferences",
            ]
            .iter()
            .any(|known| name.trim().eq_ignore_ascii_case(known))
        };
        if names.any(ours) {
            found.insert(format!(
                "{} {} = {}",
                if in_target(element) {
                    "a target:"
                } else {
                    "the evaluation:"
                },
                element_name(element),
                every_child(element).filter_map(text).collect::<String>()
            ));
        }
    });
    let found: Vec<&str> = found.iter().map(String::as_str).collect();
    assert_eq!(
        found,
        [
            "a target: _GlobalPropertiesToRemoveFromProjectReferences = \
             $(_GlobalPropertiesToRemoveFromProjectReferences);OutputPath",
            "the evaluation: GlobalPropertiesToRemove = \
             %(GlobalPropertiesToRemove);WebPublishProfileFile",
        ]
    );
}
