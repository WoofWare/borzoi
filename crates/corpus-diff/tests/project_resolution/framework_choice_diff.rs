//! The `#if` symbols the LSP serves for a project, held to a real build of it,
//! over every way to set its framework: `TargetFrameworks` and `TargetFramework`
//! each before the project (`Directory.Build.props`), in it, after it
//! (`Directory.Build.targets`), or not at all, and `TargetFramework` in the project
//! but emptied after it. Both name the same framework: a restore goes by the plural,
//! so a build of another fails.
//!
//! The SDK reads the two between the project and `Directory.Build.targets`, and
//! chooses there whether to build the project or to start a build for each
//! framework. So what the two hold at the end does not say which it did. The project
//! defines `OUTER` where it has no framework yet, which a build that starts others
//! has and no compile is handed, unless the framework comes later.
//!
//! The table is closed. Each way is taken for both ways a project names the SDK that
//! the evaluation models: the `Sdk` attribute, and imports of its two files. A third
//! imports, into a build that starts others, the SDK's file that adds the framework's
//! symbols, which that build is known by not having.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use borzoi_oracle_harness::msbuild_oracle::{
    BuildEnvironment, BuildInputs, FscArgsDecline, FscArgsRequest, fsc_args,
};

use super::restore_record_diff::{Answer, ask, judge};
use super::write;

/// The errors at which the SDK stops a build that has no framework: one that never had
/// any, and one whose `TargetFramework` was emptied after the SDK read it.
const NO_FRAMEWORK: [&str; 2] = ["NETSDK1013", "MSB4044"];

/// Builds run side by side: each is a `dotnet` of its own.
const BUILDS_AT_ONCE: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Set {
    Nowhere,
    BeforeIt,
    InTheProject,
    AfterIt,
    /// In the project, and emptied after it.
    Emptied,
}

impl Set {
    /// What `Directory.Build.props`, the project and `Directory.Build.targets` write
    /// of `property`.
    fn written(self, property: &str) -> [String; 3] {
        let set = format!("<{property}>net10.0</{property}>");
        match self {
            Set::Nowhere => Default::default(),
            Set::BeforeIt => [set, String::new(), String::new()],
            Set::InTheProject => [String::new(), set, String::new()],
            Set::AfterIt => [String::new(), String::new(), set],
            Set::Emptied => [String::new(), set, format!("<{property} />")],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Names {
    Attribute,
    Imports,
    ImportsAgain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// The LSP serves exactly the symbols fsc is handed, `TRACE` aside.
    Exact,
    /// It commits to none.
    Declined,
    /// It commits to some, each of which fsc is handed.
    Partial,
    /// The project does not build, so no answer is wrong.
    DoesNotBuild,
}

/// The import of [`Names::ImportsAgain`].
const AGAIN: &str = "<Import \
     Project=\"$(MSBuildToolsPath)/Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.Sdk.BeforeCommon.targets\" \
     Condition=\"'$(IsCrossTargetingBuild)' == 'true'\" />";

type Case = (Set, Set, Names);

fn write_tree(root: &Path, (plural, singular, names): Case) {
    let [plural_before, plural, plural_after] = plural.written("TargetFrameworks");
    let [singular_before, singular, singular_after] = singular.written("TargetFramework");
    let group = |properties: &[String]| {
        let properties = properties.concat();
        format!("<Project><PropertyGroup>{properties}</PropertyGroup></Project>\n")
    };
    let body = format!(
        "<PropertyGroup>{plural}{singular}\
         <DefineConstants Condition=\"'$(TargetFramework)' == ''\">OUTER</DefineConstants>\
         </PropertyGroup>\
         <ItemGroup><Compile Include=\"A.fs\" /></ItemGroup>"
    );
    let project = match names {
        Names::Attribute => format!("<Project Sdk=\"Microsoft.NET.Sdk\">{body}</Project>\n"),
        Names::Imports | Names::ImportsAgain => {
            let again = if names == Names::ImportsAgain {
                AGAIN
            } else {
                ""
            };
            format!(
                "<Project><Import Project=\"Sdk.props\" Sdk=\"Microsoft.NET.Sdk\" />{body}\
                 <Import Project=\"Sdk.targets\" Sdk=\"Microsoft.NET.Sdk\" />{again}</Project>\n"
            )
        }
    };
    write(&root.join("P.fsproj"), &project);
    write(&root.join("A.fs"), "module A\nlet x = 1\n");
    for (name, properties) in [
        ("Directory.Build.props", [plural_before, singular_before]),
        ("Directory.Build.targets", [plural_after, singular_after]),
    ] {
        write(&root.join(name), &group(&properties));
    }
}

/// The symbols fsc is handed, or `None` where the project does not build.
fn built(project: &Path, environment: &BuildEnvironment) -> Option<BTreeSet<String>> {
    let build = match fsc_args(&FscArgsRequest {
        project,
        environment,
        inputs: &BuildInputs::new(),
    }) {
        Ok(build) => build,
        Err(FscArgsDecline::Unanswered(why))
            if why
                .iter()
                .any(|line| NO_FRAMEWORK.iter().any(|error| line.contains(error))) =>
        {
            return None;
        }
        Err(decline) => panic!("{}: {decline:?}", project.display()),
    };
    assert!(build.succeeded, "{}: {build:?}", project.display());
    let [invocation] = &build.invocations[..] else {
        panic!("one framework, one compile: {:?}", build.invocations);
    };
    let arguments = invocation.arguments().expect("fsc's arguments read");
    Some(arguments.defines.into_iter().collect())
}

/// The case's outcome, or how what the LSP serves is wrong.
fn grade(case: Case, environment: &BuildEnvironment) -> Result<Outcome, String> {
    let tmp = tempfile::tempdir().expect("a directory for the case");
    let root = std::fs::canonicalize(tmp.path()).expect("its real path");
    write_tree(&root, case);
    let project = root.join("P.fsproj");
    // The build restores the project, which the LSP does not.
    let built = built(&project, environment);
    let Some(built) = built else {
        return Ok(Outcome::DoesNotBuild);
    };
    let answer = ask(&project)?;
    let commits = match &answer {
        Answer::All(_) => true,
        Answer::Some(retained, _) => !retained.is_empty(),
    };
    Ok(match judge(answer, &built)? {
        None => Outcome::Exact,
        Some(_) if commits => Outcome::Partial,
        Some(_) => Outcome::Declined,
    })
}

/// What each case comes to.
fn expected((plural, singular, names): Case) -> Outcome {
    match (plural, singular) {
        // The SDK finds both empty, or `TargetFramework` is emptied under it.
        (Set::Nowhere | Set::AfterIt, Set::Nowhere | Set::AfterIt) | (_, Set::Emptied) => {
            Outcome::DoesNotBuild
        }
        (_, Set::BeforeIt | Set::InTheProject) => Outcome::Exact,
        // The file imported again stops a build that has no framework.
        (_, Set::Nowhere) if names == Names::ImportsAgain => Outcome::DoesNotBuild,
        // It finds the plural alone, whatever `TargetFramework` holds later, and
        // starts a build for each framework, which is not modelled.
        (_, Set::Nowhere | Set::AfterIt) => Outcome::Declined,
    }
}

#[test]
fn the_symbols_served_are_the_builds_however_the_framework_is_set() {
    let mut cases: Vec<Case> = Vec::new();
    let places = [Set::Nowhere, Set::BeforeIt, Set::InTheProject, Set::AfterIt];
    for plural in places {
        for singular in places.into_iter().chain([Set::Emptied]) {
            for names in [Names::Attribute, Names::Imports, Names::ImportsAgain] {
                cases.push((plural, singular, names));
            }
        }
    }
    let environment = BuildEnvironment::inherited(std::env::vars());
    let graded: BTreeMap<Case, Result<Outcome, String>> = std::thread::scope(|scope| {
        let (cases, environment) = (&cases, &environment);
        let workers: Vec<_> = (0..BUILDS_AT_ONCE)
            .map(|worker| {
                scope.spawn(move || {
                    let mine = cases.iter().skip(worker).step_by(BUILDS_AT_ONCE);
                    mine.map(|case| (*case, grade(*case, environment)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("no case panicked"))
            .collect()
    });
    assert_eq!(graded.len(), cases.len(), "every case has an outcome");
    let unexpected: Vec<String> = graded
        .iter()
        .filter(|(case, outcome)| **outcome != Ok(expected(**case)))
        .map(|(case, outcome)| format!("{case:?}: {outcome:?}"))
        .collect();
    assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
}
