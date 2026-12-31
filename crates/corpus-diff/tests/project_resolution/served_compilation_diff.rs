//! Compare the inputs the LSP uses with those a real build passes to
//! the F# compiler. The corpus runner gives FCS the LSP's inputs, so
//! agreement there could hide an error in those inputs.
//!
//! For each fixture, check the ordered sources, conditional compilation
//! symbols, language version and assembly references. Compare assemblies
//! by the identity in their manifest. For example, a reference assembly
//! under `obj/ref` can have the same identity as its counterpart in `bin`.
//!
//! Each fixture lists the differences we expect and explains them.
//! The test fails both when a new difference appears and when a known
//! one disappears. It covers only these fixtures and compiler settings.

use std::path::{Path, PathBuf};

use borzoi::semantic::{ParsedItem, ProjectParses};
use borzoi_assembly::{Ecma335Assembly, EcmaView};
use borzoi_corpus_diff::served_compilation::{
    AssemblyIdentity, Compilation, Difference, FormError, Source, classify, differences,
};
use borzoi_corpus_diff::{LoadSkip, LoadedProject, load_lsp_project_with_options};
use borzoi_oracle_harness::msbuild_oracle::{
    BuildEnvironment, BuildInputs, FscArgsRequest, fsc_args,
};

use super::load_options;

/// Reuse the test process's environment for every build.
fn inherited_environment() -> &'static BuildEnvironment {
    static ENVIRONMENT: std::sync::OnceLock<BuildEnvironment> = std::sync::OnceLock::new();
    ENVIRONMENT.get_or_init(|| BuildEnvironment::inherited(std::env::vars()))
}

/// The manifest identity of the assembly at `dll`.
fn identity_of(dll: &Path) -> Result<AssemblyIdentity, String> {
    let bytes = std::fs::read(dll).map_err(|e| e.to_string())?;
    let asm = Ecma335Assembly::parse(&bytes).map_err(|e| format!("{e:?}"))?;
    let culture = borzoi_assembly::test_support::manifest_culture(&asm)
        .ok_or("no Assembly row")?
        .to_owned();
    let identity = asm.identity();
    let v = identity.version;
    Ok(AssemblyIdentity {
        name: identity.name.clone(),
        version: [v.major, v.minor, v.build, v.revision],
        culture,
        public_key_token: identity.public_key_token,
    })
}

/// Make a .NET 10 project that compiles `A.fs` followed by `B.fs`.
/// Insert the supplied properties and items in the corresponding groups.
fn project(property_group: &str, items: &str) -> String {
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         <PropertyGroup><TargetFramework>net10.0</TargetFramework>{property_group}</PropertyGroup>\n\
         <ItemGroup><Compile Include=\"A.fs\" /><Compile Include=\"B.fs\" />{items}</ItemGroup>\n\
         </Project>\n"
    )
}

/// The files for one test, the project to build and the differences
/// we expect between the build and the LSP.
struct Fixture {
    name: &'static str,
    files: Vec<(&'static str, String)>,
    entry: &'static str,
    expected: Vec<(Difference, &'static str)>,
}

const SDK_DEFINE: &str = "the SDK adds this symbol at build time. The LSP only evaluates \
                          the project (#1250, docs/completed/sdk-implicit-defines-plan.md)";

const SDK_EVALUATION_DEFINE: &str = "the SDK defines this symbol conditionally. The LSP cannot \
                                     evaluate the condition on $(DefineConstants) \
                                     (#1250, docs/completed/sdk-implicit-defines-plan.md)";

/// List the symbols that the SDK defines in a Debug build for .NET 10
/// and the LSP omits.
fn sdk_defines() -> Vec<(Difference, &'static str)> {
    let evaluated = ["TRACE"].into_iter().map(|d| {
        (
            Difference::DefineOnlyBuilt(d.to_string()),
            SDK_EVALUATION_DEFINE,
        )
    });
    let mut names = vec!["NET", "NET10_0", "NETCOREAPP"];
    names.extend([
        "NET5_0_OR_GREATER",
        "NET6_0_OR_GREATER",
        "NET7_0_OR_GREATER",
        "NET8_0_OR_GREATER",
        "NET9_0_OR_GREATER",
        "NET10_0_OR_GREATER",
        "NETCOREAPP1_0_OR_GREATER",
        "NETCOREAPP1_1_OR_GREATER",
        "NETCOREAPP2_0_OR_GREATER",
        "NETCOREAPP2_1_OR_GREATER",
        "NETCOREAPP2_2_OR_GREATER",
        "NETCOREAPP3_0_OR_GREATER",
        "NETCOREAPP3_1_OR_GREATER",
    ]);
    evaluated
        .chain(
            names
                .into_iter()
                .map(|d| (Difference::DefineOnlyBuilt(d.to_string()), SDK_DEFINE)),
        )
        .collect()
}

const GENERATED_SOURCE: &str = "the build generates assembly and target framework attributes under \
                                obj/. The LSP uses the project's own Compile items";

fn generated_sources(name: &str) -> Vec<(Difference, &'static str)> {
    [
        format!("obj/Debug/net10.0/{name}.AssemblyInfo.fs"),
        "obj/Debug/net10.0/.NETCoreApp,Version=v10.0.AssemblyAttributes.fs".to_string(),
    ]
    .into_iter()
    .map(|s| (Difference::SourceOnlyBuilt(Source(s)), GENERATED_SOURCE))
    .collect()
}

fn fixtures() -> Vec<Fixture> {
    let sources = || {
        vec![
            ("A.fs", "module A\nlet x = 1\n".to_string()),
            ("B.fs", "module B\nlet y = A.x\n".to_string()),
        ]
    };
    let with = |mut files: Vec<(&'static str, String)>, more: Vec<(&'static str, String)>| {
        files.extend(more);
        files
    };
    let mut plain_expected = sdk_defines();
    plain_expected.extend(generated_sources("P"));
    vec![
        Fixture {
            name: "plain, with an extra define",
            files: with(
                sources(),
                vec![(
                    "P.fsproj",
                    project(
                        "<DefineConstants>$(DefineConstants);MINE</DefineConstants>",
                        "",
                    ),
                )],
            ),
            entry: "P.fsproj",
            expected: plain_expected.clone(),
        },
        Fixture {
            name: "an explicit LangVersion",
            files: with(
                sources(),
                vec![("P.fsproj", project("<LangVersion>8.0</LangVersion>", ""))],
            ),
            entry: "P.fsproj",
            expected: plain_expected.clone(),
        },
        Fixture {
            name: "an AssemblyName",
            files: with(
                sources(),
                vec![(
                    "P.fsproj",
                    project("<AssemblyName>Acme.App</AssemblyName>", ""),
                )],
            ),
            entry: "P.fsproj",
            expected: plain_expected.clone(),
        },
        Fixture {
            name: "a TargetName that isn't the AssemblyName",
            files: with(
                sources(),
                vec![(
                    "P.fsproj",
                    project(
                        "<AssemblyName>Acme</AssemblyName><TargetName>Acme.File</TargetName>",
                        "",
                    ),
                )],
            ),
            entry: "P.fsproj",
            expected: plain_expected.clone(),
        },
        Fixture {
            name: "an F# project reference",
            files: with(
                sources(),
                vec![
                    (
                        "P.fsproj",
                        project("", "<ProjectReference Include=\"Lib/Lib.fsproj\" />"),
                    ),
                    (
                        "Lib/Lib.fsproj",
                        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
                         <TargetFramework>net10.0</TargetFramework></PropertyGroup>\
                         <ItemGroup><Compile Include=\"L.fs\" /></ItemGroup></Project>\n"
                            .to_string(),
                    ),
                    ("Lib/L.fs", "module L\nlet z = 2\n".to_string()),
                ],
            ),
            entry: "P.fsproj",
            expected: plain_expected,
        },
    ]
}

/// A fixture with the inputs from a real build and from the LSP loader.
struct Built {
    _dir: tempfile::TempDir,
    project: PathBuf,
    built: Compilation,
    loaded: LoadedProject,
}

fn build(fixture: &Fixture) -> Built {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical tempdir");
    for (path, text) in &fixture.files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
    }
    let project = root.join(fixture.entry);
    let inputs = BuildInputs::new();
    let build = fsc_args(&FscArgsRequest {
        project: &project,
        environment: inherited_environment(),
        inputs: &inputs,
    })
    .unwrap_or_else(|e| panic!("could not build `{}`: {e:?}", fixture.name));
    let invocation = build
        .invocations
        .iter()
        .find(|i| i.project == project)
        .unwrap_or_else(|| {
            panic!(
                "no compiler invocation for the entry project of `{}`: {build:#?}",
                fixture.name
            )
        });
    let args = invocation.arguments().unwrap_or_else(|e| {
        panic!(
            "could not read the response file for `{}`: {e:?}",
            fixture.name
        )
    });
    let built = Compilation::built(&project, &args, &mut identity_of)
        .unwrap_or_else(|e| panic!("`{}`: {e:?}", fixture.name));
    let loaded = load_lsp_project_with_options(&project, &load_options())
        .unwrap_or_else(|e| panic!("could not load `{}`: {e:?}", fixture.name));
    Built {
        _dir: dir,
        project,
        built,
        loaded,
    }
}

fn served(loaded: &LoadedProject) -> Compilation {
    Compilation::served(loaded, &mut identity_of).expect("read the references used by the LSP")
}

#[test]
fn the_served_compilation_differs_from_a_real_build_only_as_named() {
    let mut failures = Vec::new();
    for fixture in fixtures() {
        let built = build(&fixture);
        let actual = differences(&served(&built.loaded), &built.built);
        let classified = classify(&actual, &fixture.expected);
        if !classified.is_exact() {
            failures.push(format!("`{}`: {classified:#?}", fixture.name));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Build `files` (with `P.fsproj` among them) for real, check that fsc names
/// the assembly `built`, which isn't what `TargetName` says, and that the
/// loader, which can't name it, skips the project rather than tell FCS another
/// name.
fn renamed_by_the_build_and_skipped(files: &[(&str, String)], built: &str) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical tempdir");
    for (path, text) in files {
        std::fs::write(root.join(path), text).expect("write fixture file");
    }
    let project = root.join("P.fsproj");
    let build = fsc_args(&FscArgsRequest {
        project: &project,
        environment: inherited_environment(),
        inputs: &BuildInputs::new(),
    })
    .unwrap_or_else(|e| panic!("could not build the fixture: {e:?}"));
    assert!(build.succeeded, "the fixture builds: {build:#?}");
    let args = build
        .invocations
        .iter()
        .find(|i| i.project == project)
        .expect("the compiler is run for P")
        .arguments()
        .expect("read the compiler's arguments");
    assert_eq!(args.assembly_name().as_deref(), Some(built));
    assert!(
        matches!(
            load_lsp_project_with_options(&project, &load_options()),
            Err(LoadSkip::AssemblyNameUncertain)
        ),
        "the loader can't name the assembly, so it skips the project"
    );
}

/// fsc names the assembly after its output file without the last extension,
/// so a `TargetExt` of `.Plugin.dll` makes `P.Plugin` of the `P` that
/// `TargetName` says.
#[test]
fn a_project_whose_target_ext_renames_its_assembly_is_skipped() {
    renamed_by_the_build_and_skipped(
        &[
            ("A.fs", "module A\nlet x = 1\n".to_string()),
            ("B.fs", "module B\nlet y = A.x\n".to_string()),
            (
                "P.fsproj",
                project("<TargetExt>.Plugin.dll</TargetExt>", ""),
            ),
        ],
        "P.Plugin",
    );
}

/// A target in `Directory.Build.targets` can replace `@(IntermediateAssembly)`
/// before the compiler runs, which no evaluation sees.
#[test]
fn a_project_whose_build_replaces_its_intermediate_assembly_is_skipped() {
    renamed_by_the_build_and_skipped(
        &[
            ("A.fs", "module A\nlet x = 1\n".to_string()),
            ("B.fs", "module B\nlet y = A.x\n".to_string()),
            ("P.fsproj", project("", "")),
            (
                "Directory.Build.targets",
                "<Project>\n  <Target Name=\"Rename\" BeforeTargets=\"CoreCompile\">\n    \
                 <ItemGroup>\n      <IntermediateAssembly Remove=\"@(IntermediateAssembly)\" />\n      \
                 <IntermediateAssembly Include=\"$(IntermediateOutputPath)Friend.dll\" />\n    \
                 </ItemGroup>\n  </Target>\n</Project>\n"
                    .to_string(),
            ),
        ],
        "Friend",
    );
}

/// If we remove a symbol, swap two files, omit a reference or change
/// the language version on the LSP side, the comparison should report
/// an unexpected difference.
#[test]
fn a_fault_in_the_served_compilation_is_unclassified() {
    let fixture = fixtures().remove(0);
    let built = build(&fixture);
    assert!(
        classify(
            &differences(&served(&built.loaded), &built.built),
            &fixture.expected
        )
        .is_exact()
    );

    let mut dropped = built.loaded.clone();
    dropped.define_constants.retain(|d| d != "MINE");
    let classified = classify(
        &differences(&served(&dropped), &built.built),
        &fixture.expected,
    );
    assert_eq!(
        classified.unclassified,
        vec![Difference::DefineOnlyBuilt("MINE".to_string())]
    );

    let mut swapped = built.loaded.clone();
    let parses = &built.loaded.parses;
    let mut items: Vec<ParsedItem> = (0..parses.paths().len())
        .map(|i| ParsedItem {
            file: parses.files()[i].clone(),
            path: parses.paths()[i].clone(),
            text: parses.texts()[i].clone(),
            source: parses.sources()[i].clone(),
        })
        .collect();
    items.swap(0, 1);
    swapped.parses = ProjectParses::new(items);
    let classified = classify(
        &differences(&served(&swapped), &built.built),
        &fixture.expected,
    );
    let s = |x: &str| Source(x.to_string());
    assert_eq!(
        classified.unclassified,
        vec![Difference::SourceOrder {
            served: vec![s("B.fs"), s("A.fs")],
            built: vec![s("A.fs"), s("B.fs")],
        }],
        "{:?}",
        built.project
    );

    let mut unreferenced = built.loaded.clone();
    let core = unreferenced
        .fcs_extra_refs
        .iter()
        .position(|r| r.file_name().is_some_and(|n| n == "FSharp.Core.dll"))
        .expect("FSharp.Core is served");
    let core = unreferenced.fcs_extra_refs.remove(core);
    let classified = classify(
        &differences(&served(&unreferenced), &built.built),
        &fixture.expected,
    );
    assert_eq!(
        classified.unclassified,
        vec![Difference::ReferenceOnlyBuilt(
            identity_of(&core).expect("FSharp.Core's identity")
        )]
    );

    let mut renamed = built.loaded.clone();
    renamed.assembly_name = "Q".to_string();
    let classified = classify(
        &differences(&served(&renamed), &built.built),
        &fixture.expected,
    );
    assert_eq!(
        classified.unclassified,
        vec![Difference::AssemblyName {
            served: Some("Q".to_string()),
            built: Some("P".to_string()),
        }]
    );

    // With no references the differential lets FCS resolve its own SDK's
    // framework, which no served compilation describes.
    let mut bare = built.loaded.clone();
    bare.fcs_extra_refs.clear();
    assert_eq!(
        Compilation::served(&bare, &mut identity_of),
        Err(FormError::NoReferences)
    );

    // The differential hands FCS each served path as it is, which reads a
    // relative one from another directory or refuses it.
    let mut relative_source = built.loaded.clone();
    let mut items: Vec<ParsedItem> = (0..parses.paths().len())
        .map(|i| ParsedItem {
            file: parses.files()[i].clone(),
            path: parses.paths()[i].clone(),
            text: parses.texts()[i].clone(),
            source: parses.sources()[i].clone(),
        })
        .collect();
    items[0].path = PathBuf::from("A.fs");
    relative_source.parses = ProjectParses::new(items);
    assert_eq!(
        Compilation::served(&relative_source, &mut identity_of),
        Err(FormError::Relative(PathBuf::from("A.fs")))
    );
    let mut relative_reference = built.loaded.clone();
    relative_reference.fcs_extra_refs[0] = PathBuf::from("R.dll");
    assert_eq!(
        Compilation::served(&relative_reference, &mut identity_of),
        Err(FormError::Relative(PathBuf::from("R.dll")))
    );

    let mut versioned = built.loaded.clone();
    versioned.lang_version = Some("7.0".to_string());
    let classified = classify(
        &differences(&served(&versioned), &built.built),
        &fixture.expected,
    );
    assert_eq!(
        classified.unclassified,
        vec![Difference::LangVersion {
            served: Some("7.0".to_string()),
            built: None,
        }]
    );
}
