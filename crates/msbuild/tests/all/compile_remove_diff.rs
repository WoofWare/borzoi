//! Compare `<Compile Remove="…">` with MSBuild's: every spelling of an item
//! against every spelling of a `Remove`, on each SDK in the devshell that the
//! oracle can load. We must give MSBuild's list or say that we aren't sure.
//!
//! [`ITEMS`] and [`REMOVES`] vary what decides a match: case, `..` and `.`,
//! doubled and backward slashes, an escape, a full path, and wildcards. A
//! `Remove` can also name another list of items, and we may know that list
//! exactly, know only which directories it can reach into, or know nothing.
//!
//! `fsproj_web_sdk_compile_diff` holds the `Remove`s that the SDKs do
//! themselves to MSBuild, in whole projects.

use crate::common;

use std::collections::HashMap;

use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::{ItemKind, ProjectFile, glob_resolver};
use common::Oracle;

/// An `Include` of one item. `DIR` stands for the project's directory.
const ITEMS: &[&str] = &[
    "a.fs",
    "A.FS",
    "sub/a.fs",
    "sub\\a.fs",
    "SUB/Item.fs",
    "sub/../a.fs",
    "./sub//deep/i.fs",
    "subway/a.fs",
    "../up.fs",
    "DIR/sub/a.fs",
    "sub/sp%20ace.fs",
    "sub",
    "sub/",
    "Sub\\",
    "./",
    "é/a.fs",
];

/// What a `Remove` names. `H` is a list of literal items, `W` one filled by
/// wildcards, `U` one that we can't read, and `N` one that nothing fills.
const REMOVES: &[&str] = &[
    "a.fs",
    "SUB/A.fs",
    "sub\\a.fs",
    "other/../sub/a.fs",
    "DIR/a.fs",
    "sub/sp ace.fs",
    "a.fs;subway/a.fs",
    "sub/**",
    "sub\\**",
    "SUB\\**",
    "sub/deep/**",
    "./sub/**",
    "sub/deep/../**",
    "DIR/sub/**",
    "**",
    "**/a.fs",
    "sub/*",
    "sub/*.fs",
    "sub/**/i.fs",
    "none/**;none/*.fs",
    "sub/*/../../a.fs",
    "**/../up.fs",
    "é/**",
    "@(H)",
    "@(W)",
    "@(U)",
    "@(N)",
    "@(Compile)",
    "@(CompileBefore)",
    "@(H);sub/**",
    "@(H->'%(Identity)')",
    "$(Named)",
    "$(NoSuch)",
    "",
];

/// The lists that a `Remove` can name.
const LISTS: &str = "<PropertyGroup><Named>sub/a.fs</Named></PropertyGroup>\
    <ItemGroup><H Include=\"sub/a.fs;A.fs\" /><H Remove=\"sub/a.fs\" />\
    <W Include=\"sub/deep/x.fs\" /><W Include=\"sub/**/*.fs;tool*.json\" Exclude=\"**/q.*\" />\
    <U Include=\"@(H->'%(Filename)')\" /></ItemGroup>";

#[derive(Default)]
struct Tally {
    exact: usize,
    /// Of the exact ones, those where the item goes.
    removed: usize,
    unsure: usize,
    /// MSBuild refuses the project.
    rejected: usize,
}

#[test]
fn a_remove_takes_what_msbuild_takes() {
    let run = |(version, mut oracle): (String, Oracle)| -> (String, Tally, Vec<String>) {
        let tmp = tempfile::TempDir::new().expect("a temporary directory");
        let dir = host_fs::canonicalize(tmp.path()).expect("canonicalize");
        for file in ["sub/a.fs", "sub/deep/i.fs", "sub/deep/x.fs", "a.fs"] {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir");
            std::fs::write(path, "module M\n").expect("write");
        }
        let project = dir.join("App.fsproj");
        let dir_text = dir.to_str().expect("a UTF-8 path");
        let (mut tally, mut failures) = (Tally::default(), Vec::new());
        for item in ITEMS {
            for remove in REMOVES {
                for removed_type in ["Compile", "CompileAfter"] {
                    // One of each type comes before, and `last.fs` after.
                    let xml = format!(
                        "<Project>{LISTS}<ItemGroup><Compile Include=\"{item}\" />\
                         <CompileAfter Include=\"{item}\" /><{removed_type} Remove=\"{remove}\" />\
                         <Compile Include=\"last.fs\" /></ItemGroup></Project>"
                    )
                    .replace("DIR", dir_text);
                    let mut theirs = Vec::new();
                    let mut rejected = false;
                    for item_type in ["Compile", "CompileAfter"] {
                        match oracle.items(&xml, &project, item_type, &[]) {
                            Some(items) => theirs.extend(items),
                            None => rejected = true,
                        }
                    }
                    if rejected {
                        tally.rejected += 1;
                        continue;
                    }
                    let parsed = common::parse_fsproj_with_imports(
                        &ProjectFile::buffer(&project, &xml).expect("a full path"),
                        &HashMap::new(),
                        &common::oracle_environment(),
                        None,
                        Some(&glob_resolver::resolve),
                    )
                    .expect("well-formed XML parses");
                    if parsed.items_uncertain {
                        tally.unsure += 1;
                        continue;
                    }
                    let ours: Vec<String> = [ItemKind::Compile, ItemKind::CompileAfter]
                        .into_iter()
                        .flat_map(|kind| parsed.items.iter().filter(move |i| i.kind == kind))
                        .map(|i| i.include.to_string_lossy().into_owned())
                        .collect();
                    if ours == theirs {
                        tally.exact += 1;
                        tally.removed += usize::from(theirs.len() < 3);
                    } else {
                        failures.push(format!(
                            "SDK {version}: {item} less {removed_type} {remove}:\n  \
                             ours    {ours:?}\n  MSBuild {theirs:?}"
                        ));
                    }
                }
            }
        }
        (version, tally, failures)
    };
    let results: Vec<_> = std::thread::scope(|scope| {
        let runs: Vec<_> = Oracle::spawn_for_each_sdk()
            .into_iter()
            .map(|sdk| scope.spawn(|| run(sdk)))
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("an SDK's cases run"))
            .collect()
    });
    for (version, tally, _) in &results {
        eprintln!(
            "compile remove: SDK {version}: {} exact ({} removed), {} unsure, {} rejected",
            tally.exact, tally.removed, tally.unsure, tally.rejected
        );
    }
    let failures: Vec<&String> = results.iter().flat_map(|(_, _, f)| f).collect();
    let shown: Vec<&str> = failures.iter().take(12).map(|f| f.as_str()).collect();
    assert!(
        failures.is_empty(),
        "{} wrong:\n{}",
        failures.len(),
        shown.join("\n")
    );
    // More than half of the cross is in reach, so a change that gives up on
    // it fails.
    for (version, tally, _) in &results {
        let cases = tally.exact + tally.unsure;
        assert!(
            tally.exact * 2 >= cases && tally.removed >= 60,
            "SDK {version}: {} of {cases} exact, {} removed",
            tally.exact,
            tally.removed
        );
    }
}
