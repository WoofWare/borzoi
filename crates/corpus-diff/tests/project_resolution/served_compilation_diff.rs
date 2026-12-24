//! The compilation the LSP serves, held to what a real build hands fsc
//! (#1482).
//!
//! The whole-project differential hands FCS the sources, defines, language
//! version and references borzoi derived, so an input both sides share is
//! agreement there. Here each fixture project is built for real
//! (`borzoi_oracle_harness::msbuild_oracle::fsc_args`: `dotnet msbuild
//! -restore -t:Build`, the `Fsc` task's response file read), then loaded as
//! the differential loads it (`load_lsp_project_with_options`), and the two
//! compared in those four dimensions
//! (`borzoi_corpus_diff::served_compilation`). Each fixture pins the exact
//! set of differences, each with its reason: any other fails, and so does a
//! pinned one that no longer occurs, so fixing a wrong input fails the test
//! until its entry goes.
//!
//! References are compared by manifest identity: fsc is handed a project
//! reference's reference assembly under `obj/ref`, the LSP its output under
//! `bin`, which carry one identity.
//!
//! The table of fixtures is closed and hand-written. The pinned corpus
//! projects, and compiler switches outside the four dimensions, are not
//! compared.

use std::path::{Path, PathBuf};

use borzoi::semantic::{ParsedItem, ProjectParses};
use borzoi_assembly::{Ecma335Assembly, EcmaView};
use borzoi_corpus_diff::served_compilation::{
    AssemblyIdentity, Compilation, Difference, FormError, Source, classify, differences,
};
use borzoi_corpus_diff::{LoadedProject, load_lsp_project_with_options};
use borzoi_oracle_harness::msbuild_oracle::{
    BuildEnvironment, BuildInputs, FscArgsRequest, fsc_args,
};

use super::load_options;

/// The environment every build here inherits: this process's, read once.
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

/// A plain net10.0 project around `property_group`, compiling `A.fs` then
/// `B.fs`, with `items` inside its item group.
fn project(property_group: &str, items: &str) -> String {
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         <PropertyGroup><TargetFramework>net10.0</TargetFramework>{property_group}</PropertyGroup>\n\
         <ItemGroup><Compile Include=\"A.fs\" /><Compile Include=\"B.fs\" />{items}</ItemGroup>\n\
         </Project>\n"
    )
}

/// One fixture: its files under a fresh directory, the project the build and
/// the load start from, and every difference it is expected to show.
struct Fixture {
    name: &'static str,
    files: Vec<(&'static str, String)>,
    entry: &'static str,
    expected: Vec<(Difference, &'static str)>,
}

const SDK_DEFINE: &str = "added by the SDK's targets at build time, which the evaluation \
                          the LSP serves does not run (#1250, docs/sdk-implicit-defines-plan.md)";

const SDK_EVALUATION_DEFINE: &str = "set at evaluation by the SDK's props (TRACE) and its \
                                     F# targets shim (DEBUG); the LSP's evaluation lacks it, \
                                     undiagnosed (#1250, docs/sdk-implicit-defines-plan.md)";

/// The defines the SDK hands fsc for a Debug net10.0 build that the LSP does
/// not serve.
fn sdk_defines() -> Vec<(Difference, &'static str)> {
    let evaluated = ["TRACE", "DEBUG"].into_iter().map(|d| {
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

const GENERATED_SOURCE: &str = "generated under obj/ by the build's targets (assembly \
                                attributes and the target framework attribute); the LSP \
                                serves the project's own Compile items";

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

/// A fixture laid out, built and loaded: the project file, the compilation
/// a real build handed fsc, and the project as the differential loads it.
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
    .unwrap_or_else(|e| panic!("`{}` builds: {e:?}", fixture.name));
    let invocation = build
        .invocations
        .iter()
        .find(|i| i.project == project)
        .unwrap_or_else(|| panic!("`{}`: fsc ran for the entry: {build:#?}", fixture.name));
    let args = invocation
        .arguments()
        .unwrap_or_else(|e| panic!("`{}`: the response file reads: {e:?}", fixture.name));
    let built = Compilation::built(&project, &args, &mut identity_of)
        .unwrap_or_else(|e| panic!("`{}`: {e:?}", fixture.name));
    let loaded = load_lsp_project_with_options(&project, &load_options())
        .unwrap_or_else(|e| panic!("`{}` loads: {e:?}", fixture.name));
    Built {
        _dir: dir,
        project,
        built,
        loaded,
    }
}

fn served(loaded: &LoadedProject) -> Compilation {
    Compilation::served(loaded, &mut identity_of).expect("the served references read")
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

/// A fault planted on the served side alone is reported as unclassified:
/// a define dropped, the two sources swapped, a reference dropped, another
/// language version.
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
