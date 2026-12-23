//! How much of a real corpus [`borzoi_msbuild::fsc::compiled_assembly_name`]
//! commits for, and why it declines the rest: a report, not a gate.
//!
//! Every `.fsproj` under the directories `BORZOI_FSC_NAME_CENSUS_ROOTS`
//! (colon-separated; `bin/`, `obj/` and hidden directories skipped) is
//! evaluated as the LSP evaluates it (`Configuration=Debug`,
//! `Platform=AnyCPU`, `MSBuildUserExtensionsPath` seeded), under this
//! process's environment, as the LSP would run, and under the build's own
//! environment alone (`BuildEnvironment::inherited`). Printed:
//!
//! - each project's verdict under both, and for a multi-targeted project each
//!   inner build's ([`borzoi_msbuild::fsc::inner_builds`]), each evaluated
//!   under its `TargetFramework`: the project counts as `Known` only where
//!   every inner build commits, and its facts are the outer evaluation's and
//!   every inner build's;
//! - the census by the derivation's first decline cause, per environment;
//! - the census by *blocking fact*: every domain rule a project breaks that
//!   its evaluation shows (names off the lists, conditions, expansions, build
//!   code, values outside their grammars, response files, ungraded SDKs and
//!   manifests, …), counted once per project whatever the derivation's order,
//!   with the names off each list, and the derivation's own first decline
//!   beside them. This is the one that says what would have to change for
//!   the project to commit. The gates on the caller's inputs (the default
//!   item files, the reference set, the content files) show only as a first
//!   decline.
//!
//! ```sh
//! BORZOI_FSC_NAME_CENSUS_ROOTS=~/.cache/borzoi/project-corpus/v2/project-corpus:$BORZOI_CORPUS \
//! nix develop -c cargo test -p borzoi-msbuild --test all fsc_name_census:: -- --ignored --nocapture
//! ```

use crate::common;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use borzoi_msbuild::AutoResponseFile;
use borzoi_msbuild::fsc::{
    ALLOWED_ITEM_TYPES, ALLOWED_METADATA, ALLOWED_PROPERTIES, BUILD_TIME_SITES,
    CompiledAssemblyName, Gate, NameDecline, RESTORE_ITEM_TYPES, RESTORE_METADATA,
    RESTORE_PROPERTIES, RESTORE_PROPERTY_PREFIX, VariableClass, classify_variable,
    environment_declines, resolved_sdk_version, restore_props, verified_manifests, verified_sdks,
};
use borzoi_msbuild::observed::host_fs::{self, HostPath};
use borzoi_msbuild::{ParsedProject, PropertyRead};
use borzoi_oracle_harness::msbuild_oracle::BuildEnvironment;
use common::assembly_name::{Sdks, derive_from, evaluate, inner_builds_from, inner_globals};

/// Every `.fsproj` under `dir`, but in `bin/`, `obj/` and hidden directories,
/// and behind a directory symlink (which could count a project twice, or
/// loop).
fn projects(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = host_fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(kind) = host_fs::symlink_metadata(&path).map(|m| m.file_type()) else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            if !(name.starts_with('.')
                || name.eq_ignore_ascii_case("bin")
                || name.eq_ignore_ascii_case("obj"))
            {
                projects(&path, out);
            }
        } else if kind.is_file() && name.to_ascii_lowercase().ends_with(".fsproj") {
            out.push(path);
        }
    }
}

/// The cause a verdict counts under: `Known`, or the decline's variant.
fn cause(verdict: &CompiledAssemblyName) -> String {
    match verdict {
        CompiledAssemblyName::Known(_) => "Known".to_string(),
        CompiledAssemblyName::Unknown(why) => format!("{why:?}")
            .split('(')
            .next()
            .unwrap_or_default()
            .to_string(),
    }
}

fn on_list<'a>(list: impl IntoIterator<Item = &'a str>, name: &str) -> bool {
    list.into_iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// Every domain rule the environment `environment` breaks, as
/// [`blocking_facts`] gives them. They need no evaluation, so they count
/// whether or not the project evaluates.
fn environment_facts(environment: &HashMap<String, String>) -> BTreeSet<(String, String)> {
    let mut facts = BTreeSet::new();
    for (name, value) in environment {
        // An allowed property's value is held to its grammar, as the
        // derivation holds it; the fact names the property, never the value.
        if let VariableClass::AllowedProperty(grammar) = classify_variable(name)
            && !grammar.admits(value)
        {
            facts.insert((
                "environment variable value outside its grammar".to_string(),
                name.clone(),
            ));
        }
        if !classify_variable(name).admitted() {
            facts.insert((
                "environment variable off the list".to_string(),
                name.clone(),
            ));
        }
    }
    // The environment's other rules: a toolchain value off its shape, two
    // names of one property.
    for decline in environment_declines(environment) {
        match decline {
            NameDecline::ToolchainValue(name, shape) => {
                facts.insert((
                    "environment variable value off its shape".to_string(),
                    format!("{name}: a value not of the shape {shape:?}"),
                ));
            }
            NameDecline::OneProperty(a, b) => {
                facts.insert((
                    "environment variables naming one property".to_string(),
                    format!("{a} and {b} name one property"),
                ));
            }
            _ => {}
        }
    }
    facts
}

/// The allowed properties set as a global or a variable whose value is
/// outside its grammar, as the derivation reads them (`fsc::decide`): a
/// global's value as set, and each one's final value in the evaluation
/// `parsed`, which MSBuild may read otherwise (`%0A` decodes to a line
/// break); a read the evaluation is not certain of counts too. A variable's
/// value as set is [`environment_facts`]'s, so one value is one fact. The
/// fact names the property, never its value.
fn property_value_facts(
    globals: &HashMap<String, String>,
    environment: &HashMap<String, String>,
    parsed: &ParsedProject,
) -> BTreeSet<(String, String)> {
    let mut facts = BTreeSet::new();
    let set = globals
        .iter()
        .map(|(name, value)| (name, Some(value)))
        .chain(environment.keys().map(|name| (name, None)));
    for (name, global) in set {
        let VariableClass::AllowedProperty(grammar) = classify_variable(name) else {
            continue;
        };
        let evaluated = match parsed.property(name) {
            PropertyRead::Unset => true,
            PropertyRead::Value(value) => grammar.admits(&value),
            _ => false,
        };
        if global.is_some_and(|value| !grammar.admits(value)) || !evaluated {
            facts.insert(("value outside its grammar".to_string(), name.clone()));
        }
    }
    facts
}

/// The census of the outer build `parsed` of `project`, made under
/// `globals` and `environment`: a verdict that is `Known` (the first inner
/// build's name) only where every inner build commits, the outer
/// evaluation's facts and every inner build's, and each inner build's verdict
/// for the report.
fn outer_build(
    project: &Path,
    parsed: &ParsedProject,
    globals: &HashMap<String, String>,
    environment: &HashMap<String, String>,
    dotnet_root: &Path,
) -> (CompiledAssemblyName, BTreeSet<(String, String)>, String) {
    let mut facts: BTreeSet<(String, String)> = blocking_facts(project, parsed)
        .into_iter()
        .chain(property_value_facts(globals, environment, parsed))
        .collect();
    let frameworks = match inner_builds_from(project, parsed, globals, environment, Sdks::Verified)
    {
        Ok(frameworks) => frameworks,
        Err(why) => {
            // Any other decline is a rule the outer evaluation's own facts
            // already show.
            if matches!(why, NameDecline::TargetFrameworks(_)) {
                facts.insert(("inner builds not listed".to_string(), String::new()));
            }
            return (
                CompiledAssemblyName::Unknown(why),
                facts,
                "none".to_string(),
            );
        }
    };
    let mut verdicts = Vec::new();
    for framework in &frameworks {
        let globals = inner_globals(globals, framework);
        let verdict = match evaluate(project, &globals, environment, dotnet_root) {
            Ok(inner) => {
                facts.extend(blocking_facts(project, &inner));
                facts.extend(property_value_facts(&globals, environment, &inner));
                derive_from(project, &inner, &globals, environment, Sdks::Verified)
            }
            Err(e) => {
                facts.insert(("evaluation failed".to_string(), String::new()));
                CompiledAssemblyName::Unknown(NameDecline::Property(format!(
                    "our evaluation failed: {e}"
                )))
            }
        };
        verdicts.push((framework.clone(), verdict));
    }
    let report = verdicts
        .iter()
        .map(|(framework, verdict)| format!("{framework}: {verdict:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let verdict = verdicts
        .iter()
        .map(|(_, verdict)| verdict)
        .find(|verdict| matches!(verdict, CompiledAssemblyName::Unknown(_)))
        .or(verdicts.first().map(|(_, verdict)| verdict))
        .cloned()
        .expect("an outer build lists at least one inner build");
    (verdict, facts, report)
}

/// Every domain rule the evaluation `parsed` of `project` breaks, beyond
/// its environment's ([`environment_facts`]): `(rule, detail)`, the detail a
/// name off a list or empty.
fn blocking_facts(project: &Path, parsed: &ParsedProject) -> BTreeSet<(String, String)> {
    let mut facts = BTreeSet::new();
    let mut fact = |rule: &str, detail: &str| {
        facts.insert((rule.to_string(), detail.to_string()));
    };
    let restore = restore_props(project);
    let restore_targets = restore.as_deref().map(|p| p.with_extension("targets"));
    let is_restore_file =
        |file: &Path| Some(file) == restore.as_deref() || Some(file) == restore_targets.as_deref();
    // Names: from NuGet's props alone, as the derivation admits them.
    let only_restore = |files: &BTreeSet<PathBuf>| {
        files
            .iter()
            .all(|f| Some(f.as_path()) == restore.as_deref())
    };
    if !matches!(parsed.property("RestoreSuccess"), PropertyRead::Value(v) if v.eq_ignore_ascii_case("true"))
    {
        fact("unrestored", "");
    }
    if parsed.hidden_content.is_some() {
        fact("hidden content", "");
    }
    if parsed.is_outer_build().is_none() {
        fact("cannot tell whether an outer build", "");
    }
    let foreign = &parsed.foreign_definitions;
    if foreign.defines_build_code() || !foreign.build_time_properties.is_empty() {
        fact("build code outside the install", "");
    }
    if foreign.conditioned.iter().any(|f| !is_restore_file(f)) {
        fact("condition outside the install (#993)", "");
    }
    if foreign.expanding.iter().any(|f| !is_restore_file(f)) {
        fact("expansion outside the install (#1060)", "");
    }
    if !foreign.unlike_nuget.is_empty() && (foreign.unlike_nuget.iter().any(|f| is_restore_file(f)))
    {
        fact("restore file not as NuGet writes it", "");
    }
    if !foreign.globbing.is_empty() {
        fact("item wildcard outside the install", "");
    }
    for name in parsed.foreign_write_failures.keys() {
        fact("value outside its grammar", name);
    }
    if parsed.auto_response_file != AutoResponseFile::Absent {
        fact("response file", "");
    }
    if !parsed.workload_manifests_outside_install.is_empty() {
        fact("workload manifest outside the install", "");
    }
    if let Some(sdk) = resolved_sdk_version(parsed) {
        if !verified_sdks().any(|v| v == sdk) {
            fact("SDK not graded", &sdk);
        }
        for manifest in &parsed.workload_manifest_files {
            if !verified_manifests(&sdk).any(|m| m == manifest) {
                fact("workload manifest not graded", manifest);
            }
        }
    } else {
        fact("no canonical SDK resolved", "");
    }
    for site in BUILD_TIME_SITES
        .iter()
        .filter(|s| s.gate == Gate::NotImported)
    {
        if parsed.imported_sdk_files.contains(Path::new(site.file)) {
            fact("an SDK file the register holds unreached", site.file);
        }
    }
    if project.to_string_lossy().chars().any(char::is_control) {
        fact("control character in the project path", "");
    }
    for (name, files) in &foreign.properties {
        let restore_written = (on_list(RESTORE_PROPERTIES.iter().map(|(n, _)| *n), name)
            || name
                .to_ascii_lowercase()
                .starts_with(&RESTORE_PROPERTY_PREFIX.to_ascii_lowercase()))
            && only_restore(files);
        if !on_list(ALLOWED_PROPERTIES.iter().map(|(n, _)| *n), name) && !restore_written {
            fact("property off the list", name);
        }
    }
    for (name, files) in &foreign.items {
        let restore_written =
            on_list(RESTORE_ITEM_TYPES.iter().copied(), name) && only_restore(files);
        if !on_list(ALLOWED_ITEM_TYPES.iter().copied(), name) && !restore_written {
            if name.eq_ignore_ascii_case("ProjectReference") {
                fact("ProjectReference", "");
            } else {
                fact("item type off the list", name);
            }
        }
    }
    for (name, files) in &foreign.item_metadata {
        let restore_written =
            on_list(RESTORE_METADATA.iter().copied(), name) && only_restore(files);
        if !on_list(ALLOWED_METADATA.iter().copied(), name) && !restore_written {
            fact("metadata off the list", name);
        }
    }
    // A package's own build files: documents outside the install under the    // A package's own build files: documents outside the install under the
    // restore's package folder.
    if let PropertyRead::Value(root) = parsed.property("NuGetPackageRoot") {
        let root = PathBuf::from(root);
        let documents = foreign
            .properties
            .values()
            .chain(foreign.items.values())
            .chain(foreign.item_metadata.values())
            .flatten()
            .chain(&foreign.conditioned)
            .chain(&foreign.expanding);
        for document in documents {
            if !root.as_os_str().is_empty() && document.starts_with(&root) {
                fact("package build files", "");
            }
        }
    }
    facts
}

/// The environment's facts name every rule it breaks: an allowed property
/// outside its grammar (by name, never value), a name on no list, a toolchain
/// value off its shape, two spellings of one property; and none for an
/// environment the derivation admits.
#[test]
fn the_environment_facts_name_each_rule_broken() {
    let facts = |pairs: &[(&str, &str)]| {
        environment_facts(
            &pairs
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect(),
        )
    };
    let fact = |rule: &str, detail: &str| (rule.to_string(), detail.to_string());
    assert_eq!(
        facts(&[("Optimize", "maybe")]),
        BTreeSet::from([fact(
            "environment variable value outside its grammar",
            "Optimize"
        )])
    );
    assert_eq!(
        facts(&[("BORZOI_UNLISTED", "x")]),
        BTreeSet::from([fact("environment variable off the list", "BORZOI_UNLISTED")])
    );
    assert_eq!(
        facts(&[("NUGET_PACKAGES", "relative")]),
        BTreeSet::from([fact(
            "environment variable value off its shape",
            "NUGET_PACKAGES: a value not of the shape Path"
        )])
    );
    assert!(
        facts(&[("SHELL", "/bin/sh"), ("shell", "/bin/sh")]).contains(&fact(
            "environment variables naming one property",
            "SHELL and shell name one property"
        ))
    );
    assert_eq!(
        facts(&[("Optimize", "true"), ("LANG", "C"), ("HOME", "/home/u")]),
        BTreeSet::new()
    );
}

/// A property set to a value its grammar admits as written, which MSBuild
/// reads otherwise (`%0A`, a line break), is a fact once evaluated; the same
/// property at a plain value is none.
#[test]
fn an_evaluated_property_value_is_held_to_its_grammar() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let project = dir.join("Demo.fsproj");
    std::fs::write(
        &project,
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
         <TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>",
    )
    .unwrap();
    let globals = HashMap::new();
    let dotnet_root = common::dotnet_root_from_env();
    let facts_under = |value: &str| {
        // The census's build column: the build's environment, seeded as the
        // census seeds it, and the property under test.
        let mut environment: HashMap<String, String> =
            BuildEnvironment::inherited(std::env::vars())
                .vars()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect();
        environment.insert(
            "MSBuildUserExtensionsPath".to_string(),
            common::msbuild_user_extensions_path().to_string(),
        );
        environment.insert("Description".to_string(), value.to_string());
        let parsed = evaluate(&project, &globals, &environment, &dotnet_root)
            .expect("the project evaluates");
        property_value_facts(&globals, &environment, &parsed)
    };
    assert!(
        borzoi_msbuild::fsc::Grammar::Text.admits("first%0Asecond"),
        "the case needs a value its grammar admits as written"
    );
    assert_eq!(
        facts_under("first%0Asecond"),
        BTreeSet::from([(
            "value outside its grammar".to_string(),
            "Description".to_string()
        )])
    );
    assert_eq!(facts_under("plain"), BTreeSet::new());
}

/// A variable's value outside its grammar that the project overwrites with
/// one inside it is one fact, the environment's, not a second for the
/// evaluated property, which is valid.
#[test]
fn an_overwritten_variable_is_one_fact() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let project = dir.join("Demo.fsproj");
    std::fs::write(
        &project,
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
         <TargetFramework>net10.0</TargetFramework><Optimize>true</Optimize>\
         </PropertyGroup></Project>",
    )
    .unwrap();
    let globals = HashMap::new();
    let mut environment: HashMap<String, String> = BuildEnvironment::inherited(std::env::vars())
        .vars()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect();
    environment.insert(
        "MSBuildUserExtensionsPath".to_string(),
        common::msbuild_user_extensions_path().to_string(),
    );
    environment.insert("Optimize".to_string(), "maybe".to_string());
    let parsed = evaluate(
        &project,
        &globals,
        &environment,
        &common::dotnet_root_from_env(),
    )
    .expect("the project evaluates");
    assert_eq!(
        parsed.property("Optimize"),
        PropertyRead::Value("true".to_string())
    );
    assert_eq!(
        property_value_facts(&globals, &environment, &parsed),
        BTreeSet::new()
    );
    assert!(environment_facts(&environment).contains(&(
        "environment variable value outside its grammar".to_string(),
        "Optimize".to_string()
    )));
}

#[test]
#[ignore = "a report over a corpus named by BORZOI_FSC_NAME_CENSUS_ROOTS"]
fn census() {
    let roots = std::env::var("BORZOI_FSC_NAME_CENSUS_ROOTS")
        .expect("BORZOI_FSC_NAME_CENSUS_ROOTS names the directories to walk");
    let mut all = Vec::new();
    for root in roots.split(':').filter(|r| !r.is_empty()) {
        let before = all.len();
        projects(Path::new(root), &mut all);
        eprintln!("{root}: {} projects", all.len() - before);
    }
    all.sort();
    let globals: HashMap<String, String> = [("Configuration", "Debug"), ("Platform", "AnyCPU")]
        .into_iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect();
    // MSBuild's own default for `MSBuildUserExtensionsPath`, unless the
    // environment spells the variable (in any case), which then chooses
    // which user extension files MSBuild imports.
    let seeded = |mut env: HashMap<String, String>| {
        if !env
            .keys()
            .any(|name| name.eq_ignore_ascii_case("MSBuildUserExtensionsPath"))
        {
            env.insert(
                "MSBuildUserExtensionsPath".to_string(),
                common::msbuild_user_extensions_path().to_string(),
            );
        }
        env
    };
    let columns = [
        // The census's own selector is the measurement's, not the
        // environment's.
        (
            "process env",
            seeded(
                std::env::vars()
                    .filter(|(name, _)| name != "BORZOI_FSC_NAME_CENSUS_ROOTS")
                    .collect(),
            ),
        ),
        (
            "build env",
            seeded(
                BuildEnvironment::inherited(std::env::vars())
                    .vars()
                    .map(|(n, v)| (n.to_string(), v.to_string()))
                    .collect(),
            ),
        ),
    ];
    let dotnet_root = common::dotnet_root_from_env();
    let mut first_cause: BTreeMap<(&str, String), usize> = BTreeMap::new();
    let mut facts_census: BTreeMap<(&str, String), usize> = BTreeMap::new();
    let mut names: BTreeMap<(&str, String, String), usize> = BTreeMap::new();
    for project in &all {
        let restored = project
            .with_file_name("obj")
            .join("project.assets.json")
            .host_exists();
        let mut line = format!("{}\trestored={restored}", project.display());
        for (column, environment) in &columns {
            let (verdict, facts) = match evaluate(project, &globals, environment, &dotnet_root) {
                Ok(parsed) if parsed.is_outer_build() == Some(true) => {
                    let (verdict, facts, inner) =
                        outer_build(project, &parsed, &globals, environment, &dotnet_root);
                    line.push_str(&format!("\t{column} inner builds: {inner}"));
                    (verdict, facts)
                }
                Ok(parsed) => (
                    derive_from(project, &parsed, &globals, environment, Sdks::Verified),
                    blocking_facts(project, &parsed)
                        .into_iter()
                        .chain(property_value_facts(&globals, environment, &parsed))
                        .collect(),
                ),
                Err(e) => (
                    CompiledAssemblyName::Unknown(borzoi_msbuild::fsc::NameDecline::Property(
                        format!("our evaluation failed: {e}"),
                    )),
                    BTreeSet::from([("evaluation failed".to_string(), String::new())]),
                ),
            };
            let mut facts = facts;
            facts.extend(environment_facts(environment));
            line.push_str(&format!("\t{column}: {verdict:?}"));
            // The derivation's own first cause is a fact too, so a gate the
            // fact scan cannot see (a response file, a value outside its
            // grammar) still shows.
            if let CompiledAssemblyName::Unknown(_) = &verdict {
                facts.insert((format!("decline: {}", cause(&verdict)), String::new()));
            }
            *first_cause.entry((column, cause(&verdict))).or_default() += 1;
            let rules: BTreeSet<&String> = facts.iter().map(|(rule, _)| rule).collect();
            for rule in rules {
                *facts_census.entry((column, rule.clone())).or_default() += 1;
            }
            for (rule, detail) in facts.iter().filter(|(_, d)| !d.is_empty()) {
                *names
                    .entry((column, rule.clone(), detail.clone()))
                    .or_default() += 1;
            }
        }
        eprintln!("{line}");
    }
    eprintln!("{} projects; by the derivation's first cause:", all.len());
    for ((column, cause), count) in &first_cause {
        eprintln!("  {column}\t{cause}\t{count}");
    }
    eprintln!("by blocking fact (projects breaking each rule):");
    for ((column, rule), count) in &facts_census {
        eprintln!("  {column}\t{rule}\t{count}");
    }
    eprintln!("names off a list (projects naming each):");
    for ((column, rule, name), count) in &names {
        eprintln!("  {column}\t{rule}\t{name}\t{count}");
    }
}
