//! A library that lets the project see its internals (`InternalsVisibleTo`)
//! does so for FCS too, since the whole-project check tells FCS the project's
//! assembly name, and we give no answer for a name that only a friend sees
//! (#2502).
//!
//! The fixture is the issue's program, built for real: `Lib` declares a
//! public `A.Early.C1` and an internal `B.Whole.C1`, and lets `App` see its
//! internals. `App` opens `A`, then `B`, and names `C1`, which F# binds to
//! the internal case. FCS checking `App` under another assembly name binds the
//! public one instead, as we do, and the two would agree on a wrong answer.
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

/// Build the issue's program, with the library's `InternalsVisibleTo` naming
/// `App` if it `grants`, and none otherwise, check `App` through the
/// whole-project path, and return the
/// comparison and the range of the `C1` that `App` names.
fn check_app(
    grants: bool,
) -> (
    borzoi_corpus_diff::Comparison,
    (usize, usize),
    Option<&'static str>,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical tempdir");
    write(
        &root,
        "Lib/Lib.fs",
        &if grants {
            LIB.to_string()
        } else {
            LIB.lines()
                .filter(|line| !line.contains("InternalsVisibleTo") && *line != "do ()")
                .map(|line| format!("{line}\n"))
                .collect()
        },
    );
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
    let c1 = APP.rfind("C1").expect("App names C1");
    let file = &loaded.resolved.files()[0];
    let at_c1 = file
        .resolutions()
        .keys()
        .find(|range| usize::from(range.start()) == c1 && usize::from(range.end()) == c1 + 2)
        .and_then(|&range| file.decline_site(range))
        .map(|site| site.cause.label());
    (comparison, (c1, c1 + 2), at_c1)
}

/// How many uses the comparison says declined as friend-only names.
fn friend_only_declines(comparison: &borzoi_corpus_diff::Comparison) -> usize {
    [
        &comparison.assembly_decline_census,
        &comparison.project_decline_census,
    ]
    .iter()
    .filter_map(|census| census.causes().get("friend_only_name").copied())
    .sum()
}

/// F# binds `C1` to the friend's internal `B.Whole.C1`, which we don't read,
/// so we give `C1` no answer, where we would otherwise say `A.Early.C1`.
#[test]
fn a_friend_library_s_internal_name_gets_no_answer() {
    let (comparison, c1, at_c1) = check_app(true);
    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(comparison.assembly_divergences, Vec::new());
    assert_eq!(comparison.reverse_divergences, Vec::new());
    assert_eq!(friend_only_declines(&comparison), 1);
    assert_eq!(at_c1, Some("friend_only_name"), "`C1` at {c1:?} declines");
}

/// Where the library grants nobody its internals, `App` sees only its public
/// `A.Early.C1`, and so do we.
#[test]
fn an_internal_name_of_a_library_with_no_grant_keeps_its_answer() {
    let (comparison, _, _) = check_app(false);
    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(comparison.assembly_divergences, Vec::new());
    assert_eq!(comparison.reverse_divergences, Vec::new());
    assert_eq!(friend_only_declines(&comparison), 0);
    assert!(comparison.assembly_matches > 0, "`C1` is answered");
}
