//! Compare a `<Compile Remove="…">` with MSBuild's, on each SDK in the devshell
//! that the oracle can load.
//!
//! If nothing comes before it, a `Remove` does nothing, whatever it names, and
//! our list must be MSBuild's ([`NOTHING`]). If an item of any of the three
//! Compile types does, or may do, we must say that we aren't sure
//! ([`SOMETHING`]), unless we can see that the `Remove` doesn't run. [`REMOVES`] has names that match what comes after the
//! `Remove`, in many spellings. Some of them once made us give a wrong list,
//! when we tried to work out what a `Remove` takes away.
//!
//! `fsproj_web_sdk_compile_diff` holds the `Remove`s that the SDKs do
//! themselves to MSBuild, in whole projects.

use crate::common;

use std::collections::HashMap;

use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::{ItemKind, ProjectFile, glob_resolver};
use common::Oracle;

const TYPES: &[(&str, ItemKind)] = &[
    ("Compile", ItemKind::Compile),
    ("CompileBefore", ItemKind::CompileBefore),
    ("CompileAfter", ItemKind::CompileAfter),
];

/// Before the `Remove`, but not an item.
const NOTHING: &[&str] = &[
    "",
    r#"<Compile Include="a.fs" Condition="'a' == 'b'" />"#,
    r#"<Compile Include="none/*.fs" />"#,
    r#"<Compile Include="a.fs" Exclude="a.fs" />"#,
    r#"<Compile Update="a.fs" Link="b.fs" />"#,
    r#"<None Include="a.fs" />"#,
];

/// Before the `Remove`, and an item.
const SOMETHING: &[&str] = &[
    r#"<Compile Include="a.fs" />"#,
    r#"<Compile Include="other.fs" />"#,
    r#"<Compile Include="sub/**/*.fs" />"#,
    r#"<CompileBefore Include="a.fs" />"#,
    r#"<CompileAfter Include="a.fs" />"#,
];

/// Before the `Remove`, and perhaps an item: MSBuild decides the condition,
/// and we don't.
const PERHAPS: &[&str] = &[
    r#"<Compile Include="a.fs" Condition="$([MSBuild]::Add(1, 1)) == 2" />"#,
    r#"<Compile Include="a.fs" Condition="$([MSBuild]::Add(1, 1)) == 3" />"#,
];

/// What a `Remove` names. `H` is a list of literal items, `W` one filled by
/// wildcards, `U` one that we can't read, and `N` one that nothing fills.
/// `DIR` stands for the project's directory.
const REMOVES: &[&str] = &[
    "a.fs",
    "SUB/A.fs",
    "sub\\a.fs",
    "other/../sub/a.fs",
    "DIR/a.fs",
    "a.fs;sub/a.fs",
    "sub/**",
    "SUB\\**",
    "DIR/sub/**",
    "**",
    "**/*.fs",
    "sub/*/../../a.fs",
    "sub/%2a*",
    "%2573ub/**",
    "sub:a.fs",
    "a.fs...",
    "é/**",
    "@(H)",
    "@(W)",
    "@(U)",
    "@(N)",
    "@(Compile)",
    "@(H->'%(Identity)');sub/**",
    "$(Named)",
    "$(NoSuch)",
    "",
];

/// Conditions on the `Remove`. We can see that [`FALSE`] is.
const GATES: &[&str] = &["", FALSE, r#" Condition="$([MSBuild]::Add(1, 1)) == 2""#];
const FALSE: &str = r#" Condition="'a' == 'b'""#;

/// The lists that a `Remove` can name.
const LISTS: &str = "<PropertyGroup><Named>sub/a.fs</Named></PropertyGroup>\
    <ItemGroup><H Include=\"sub/a.fs;A.fs\" /><W Include=\"sub/**/*.fs\" />\
    <U Include=\"@(H->'%(Filename)')\" /></ItemGroup>";

/// Every case on one SDK: how many MSBuild rejects, how many it takes, and
/// those that went wrong.
fn run(version: &str, oracle: &mut Oracle) -> (usize, usize, Vec<String>) {
    let tmp = tempfile::TempDir::new().expect("a temporary directory");
    let dir = host_fs::canonicalize(tmp.path()).expect("canonicalize");
    for file in ["sub/a.fs", "sub/deep/i.fs", "a.fs", "other.fs"] {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir");
        std::fs::write(path, "module M\n").expect("write");
    }
    let project = dir.join("App.fsproj");
    let (mut rejected, mut taken, mut failures) = (0, 0, Vec::new());
    #[derive(PartialEq)]
    enum Before {
        Nothing,
        Something,
        Perhaps,
    }
    let befores = (NOTHING.iter().map(|text| (text, Before::Nothing)))
        .chain(SOMETHING.iter().map(|text| (text, Before::Something)))
        .chain(PERHAPS.iter().map(|text| (text, Before::Perhaps)));
    for (before, kind) in befores {
        for (nth, remove) in REMOVES.iter().enumerate() {
            for (at, gate) in GATES.iter().enumerate() {
                // Every type beside the plain name, and otherwise in turn.
                for (name, _) in TYPES
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *remove == "a.fs" || *i == (nth + at) % TYPES.len())
                    .map(|(_, of)| of)
                {
                    let xml = format!(
                        "<Project>{LISTS}<ItemGroup>{before}<{name} Remove=\"{remove}\"{gate} />\
                         <Compile Include=\"sub/**/*.fs;a.fs;last.fs\" />\
                         <CompileBefore Include=\"a.fs\" /><CompileAfter Include=\"sub/a.fs\" />\
                         </ItemGroup></Project>"
                    )
                    .replace("DIR", dir.to_str().expect("a UTF-8 path"));
                    let theirs: Option<Vec<Vec<String>>> = TYPES
                        .iter()
                        .map(|(name, _)| oracle.items(&xml, &project, name, &[]))
                        .collect();
                    let Some(theirs) = theirs else {
                        rejected += 1;
                        continue;
                    };
                    taken += 1;
                    let parsed = common::parse_fsproj_with_imports(
                        &ProjectFile::buffer(&project, &xml).expect("a full path"),
                        &HashMap::new(),
                        &common::oracle_environment(),
                        None,
                        Some(&glob_resolver::resolve),
                    )
                    .expect("well-formed XML parses");
                    let case = format!("SDK {version}: {before} less {name} {remove}{gate}");
                    let known = match kind {
                        Before::Nothing => true,
                        Before::Something => *gate == FALSE,
                        Before::Perhaps => false,
                    };
                    if parsed.items_uncertain == known {
                        failures.push(format!("{case}: uncertain: {}", parsed.items_uncertain));
                    }
                    if parsed.items_uncertain {
                        continue;
                    }
                    let ours: Vec<Vec<String>> = TYPES
                        .iter()
                        .map(|(_, of)| {
                            parsed
                                .items
                                .iter()
                                .filter(|item| item.kind == *of)
                                .map(|item| item.include.to_string_lossy().into_owned())
                                .collect()
                        })
                        .collect();
                    if ours != theirs {
                        failures.push(format!("{case}:\n  ours    {ours:?}\n  MSBuild {theirs:?}"));
                    }
                }
            }
        }
    }
    (rejected, taken, failures)
}

#[test]
fn a_remove_before_every_item_does_nothing_and_any_other_leaves_doubt() {
    let results: Vec<_> = std::thread::scope(|scope| {
        let runs: Vec<_> = Oracle::spawn_for_each_sdk()
            .into_iter()
            .map(|(version, mut oracle)| {
                scope.spawn(move || {
                    let result = run(&version, &mut oracle);
                    (version, result)
                })
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("an SDK's cases run"))
            .collect()
    });
    let mut failures = Vec::new();
    for (version, (rejected, taken, wrong)) in results {
        eprintln!("compile remove: SDK {version}: {taken} cases, {rejected} rejected");
        assert!(
            taken > 10 * rejected,
            "SDK {version} rejects {rejected}, and takes {taken}"
        );
        failures.extend(wrong);
    }
    let shown: Vec<&str> = failures.iter().take(12).map(String::as_str).collect();
    assert!(
        failures.is_empty(),
        "{} wrong:\n{}",
        failures.len(),
        shown.join("\n")
    );
}
