//! The whole-project check tells FCS the project's assembly name, so a
//! library that lets the project see its internals (`InternalsVisibleTo`)
//! does so for FCS too (#2502).
//!
//! The fixture is the issue's program, built for real: `Lib` declares a
//! public `A.Early.C1` and an internal `B.Whole.C1`, and lets `App` see its
//! internals. `App` opens `A`, then `B`, and names `C1`, which F# binds to
//! the internal case. We read only the public one, so we give it no answer.
//! FCS checking `App` under another assembly name would bind the public one,
//! and the check would miss a wrong answer.
//! FCS names an assembly after its last source file unless it's told the
//! name, so `App`'s source is `Program.fs`, whose name isn't the friend's.

use std::path::Path;
use std::sync::Arc;

use borzoi_corpus_diff::{
    UsesProjectOracle, compare_project_uses, load_lsp_project_with_options, parse_project_uses,
};
use borzoi_oracle_harness::msbuild_oracle::{
    BuildEnvironment, BuildInputs, FscArgsRequest, fsc_args,
};

use super::load_options;

const LIB: &str = "\
namespace A
type Early = | C1
namespace B
type internal Whole = | C1
[<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"App\")>]
do ()
";

const APP: &str = "\
module App
open A
open B
let private a = C1
";

fn project(property_group: &str, items: &str) -> String {
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         <PropertyGroup><TargetFramework>net10.0</TargetFramework>{property_group}</PropertyGroup>\n\
         <ItemGroup>{items}</ItemGroup>\n\
         </Project>\n"
    )
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("a file has a parent")).expect("mkdir");
    std::fs::write(&path, text).expect("write fixture file");
}

/// Build the issue's program, check `App` through the whole-project path, and
/// return what the comparison makes of the `C1` that `App` names.
#[test]
fn a_friend_library_s_internal_name_is_seen_by_the_oracle() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical tempdir");
    write(&root, "Lib/Lib.fs", LIB);
    write(
        &root,
        "Lib/Lib.fsproj",
        &project("", "<Compile Include=\"Lib.fs\" />"),
    );
    write(&root, "App/Program.fs", APP);
    write(
        &root,
        "App/App.fsproj",
        &project(
            "",
            "<Compile Include=\"Program.fs\" />\
             <ProjectReference Include=\"../Lib/Lib.fsproj\" />",
        ),
    );
    let app = root.join("App/App.fsproj");
    let build = fsc_args(&FscArgsRequest {
        project: &app,
        environment: &BuildEnvironment::inherited(std::env::vars()),
        inputs: &BuildInputs::new(),
    })
    .unwrap_or_else(|e| panic!("could not build the fixture: {e:?}"));
    assert!(build.succeeded, "the fixture didn't build: {build:#?}");

    let loaded = load_lsp_project_with_options(&app, &load_options())
        .unwrap_or_else(|e| panic!("could not load App: {e:?}"));
    assert_eq!(loaded.assembly_name, "App");
    let json = UsesProjectOracle::default()
        .uses_project(&loaded)
        .unwrap_or_else(|e| panic!("FCS refused App: {e:?}"));
    let sources: Vec<(std::path::PathBuf, Arc<str>)> = loaded
        .parses
        .paths()
        .iter()
        .cloned()
        .zip(loaded.parses.texts().iter().cloned())
        .collect();
    let fcs = parse_project_uses(&json, &sources).expect("read FCS's records");
    let comparison = compare_project_uses(&loaded, &fcs);
    assert_eq!(comparison.fcs_error_files, Vec::new(), "F# accepts App");
    assert_eq!(
        comparison.fcs_errors_in_no_file,
        Vec::new(),
        "F# accepts App"
    );

    // F# binds `C1` to the internal case, where we read only the public one,
    // so we give it no answer.
    let c1 = APP.rfind("C1").expect("App names C1");
    let fcs_c1: Vec<_> = fcs
        .iter()
        .flat_map(|file| &file.uses)
        .filter(|u| (u.start, u.end) == (c1, c1 + 2) && !u.is_from_definition)
        .filter_map(|u| u.full_name.as_deref())
        .collect();
    assert_eq!(fcs_c1, ["B.Whole.C1"], "F# binds `C1` to the internal case");
    let at_c1: Vec<_> = comparison
        .assembly_divergences
        .iter()
        .filter(|d| d.range == (c1, c1 + 2))
        .collect();
    assert_eq!(at_c1, Vec::<&_>::new(), "we give `C1` no wrong answer");
    let census = serde_json::to_value(&comparison.assembly_decline_census).expect("a census");
    assert_eq!(
        census["by_cause"]["friend_only_name"], 1,
        "we give `C1` no answer, for the friend's internal name: {census:#}"
    );
}
