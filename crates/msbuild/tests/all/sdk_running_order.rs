//! What `evaluator::target_order` takes as given of the order in which the SDK
//! runs its own targets, held to the text of each installed SDK from SDK 10 on
//! (#1250).
//!
//! The question is which of the SDK's targets may start before
//! `AddImplicitDefineConstants` does, in a build of `Build` that nothing outside
//! the SDK takes part in. This over-approximates them from every `.targets` and
//! `.props` file the SDK ships, whatever imports it: each definition of a target
//! counts, and no condition is looked at. Then nothing among them may compile,
//! build a project or write what the define targets read, and no property but
//! those the evaluator checks may say what is among them.
//!
//! It fails for a new SDK that orders its targets otherwise, which is then read
//! before its symbols are trusted.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use borzoi_msbuild::AssumedOrder;
use borzoi_msbuild::document::{
    attribute, element_name, every_child, every_descendant, parse, text,
};
use borzoi_msbuild::observed::host_fs;

use crate::common::compile_order::sdk_dirs;
use crate::workload_locator_diff::{SDK11_RELEASE_ROOT_VAR, SDK11_ROOT_VAR};

/// The target the SDK hooks on to the very lists of a build, which so starts
/// first of all.
const FIRST: &str = "_checkforinvalidconfigurationandplatform";

/// The extensions, lowercase, of the files of the SDK's that a build of a project
/// may read targets from.
const PROJECT_FILES: [&str; 4] = ["targets", "props", "tasks", "overridetasks"];

/// What one `<Target>` says.
#[derive(Debug, Default)]
struct Target {
    file: String,
    condition: Option<String>,
    depends: String,
    before: Vec<String>,
    after: Vec<String>,
    /// The lists that the tasks in it run.
    calls: Vec<String>,
    /// Those that run where one of them fails.
    on_error: Vec<String>,
    /// The elements in it.
    elements: BTreeSet<String>,
    /// The attributes of each `MSBuild` task in it.
    builds: Vec<BTreeMap<String, String>>,
    /// The properties and items it writes, lowercase.
    writes: BTreeSet<String>,
}

#[derive(Debug, Default)]
struct Sdk {
    targets: BTreeMap<String, Vec<Target>>,
    /// The values the evaluation may give each property, by name in lowercase.
    values: BTreeMap<String, Vec<String>>,
    initial: Vec<String>,
    default: BTreeSet<String>,
}

/// The properties that a target of the SDK's in `dir` takes the names of others from,
/// lowercase, and those that the values it gives them name in turn.
pub(crate) fn lists(dir: &Path) -> (BTreeSet<String>, BTreeSet<String>) {
    lists_of(&read(dir))
}

fn lists_of(sdk: &Sdk) -> (BTreeSet<String>, BTreeSet<String>) {
    let named = |list: &str| -> Vec<String> {
        let names = list.split("$(").skip(1);
        names
            .map(|rest| {
                rest.split(')')
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            })
            .collect()
    };
    let targets = sdk.targets.values().flatten();
    let direct: BTreeSet<String> = targets.flat_map(|target| named(&target.depends)).collect();
    let mut all = direct.clone();
    let mut open: Vec<String> = direct.iter().cloned().collect();
    while let Some(list) = open.pop() {
        for value in sdk.values.get(&list).into_iter().flatten() {
            open.extend(
                named(value)
                    .into_iter()
                    .filter(|name| all.insert(name.clone())),
            );
        }
    }
    let indirect = all.difference(&direct).cloned().collect();
    (direct, indirect)
}

fn entries(list: &str) -> impl Iterator<Item = &str> {
    list.split(';')
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

/// The property that `entry` of a list is, lowercase.
fn property(entry: &str) -> Option<String> {
    let name = entry.strip_prefix("$(")?.strip_suffix(')')?;
    Some(name.to_ascii_lowercase())
}

fn read(dir: &Path) -> Sdk {
    let mut sdk = Sdk::default();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(next) = dirs.pop() {
        for entry in host_fs::read_dir(&next).expect("the SDK's directory is read") {
            let path = entry.expect("an entry of the SDK's").path();
            if host_fs::metadata(&path).expect("it is there").is_dir() {
                dirs.push(path);
                continue;
            }
            // `Microsoft.FSharp.Targets` is spelled so.
            let extension = path.extension().and_then(|e| e.to_str());
            let extension = extension.unwrap_or_default().to_ascii_lowercase();
            if PROJECT_FILES.contains(&&extension[..]) {
                read_file(&mut sdk, dir, &path);
            }
        }
    }
    sdk
}

fn read_file(sdk: &mut Sdk, dir: &Path, path: &Path) {
    let source = host_fs::read_to_string(path).expect("the SDK's file is read");
    let document = parse(&source).expect("the SDK's file parses");
    let root = document.root_element();
    let file = path.strip_prefix(dir).expect("a file of the SDK's");
    let value = |node, name| attribute(node, name).map(|value| value.into_owned());
    sdk.initial.extend(value(root, "InitialTargets"));
    sdk.default.extend(value(root, "DefaultTargets"));
    for node in every_descendant(root).filter(|node| node.is_element()) {
        let of_a_group = node
            .parent_element()
            .is_some_and(|parent| element_name(parent) == "PropertyGroup");
        let in_target = node.ancestors().any(|a| element_name(a) == "Target");
        if of_a_group && !in_target {
            let text: String = every_child(node).filter_map(text).collect();
            let name = element_name(node).to_ascii_lowercase();
            sdk.values.entry(name).or_default().push(text);
        }
        if element_name(node) != "Target" {
            continue;
        }
        let mut target = Target {
            file: file.display().to_string(),
            condition: value(node, "Condition"),
            depends: value(node, "DependsOnTargets").unwrap_or_default(),
            ..Target::default()
        };
        for (name, hooks) in [
            ("BeforeTargets", &mut target.before),
            ("AfterTargets", &mut target.after),
        ] {
            let list = value(node, name).unwrap_or_default();
            hooks.extend(entries(&list).map(str::to_string));
        }
        for inside in every_descendant(node)
            .skip(1)
            .filter(|node| node.is_element())
        {
            let name = element_name(inside);
            target.elements.insert(name.to_string());
            let group = inside.parent_element().expect("it is in a target");
            // MSBuild finds a task by the end of its name, and its parameter, in
            // any case. One is a child of the target's.
            let task = name.to_ascii_lowercase();
            let parameter = |wanted: &str| {
                let mut all = inside.attributes();
                let found = all.find(|given| given.name().eq_ignore_ascii_case(wanted))?;
                value(inside, found.name())
            };
            let is_task = group == node;
            if is_task && task.ends_with("calltarget") {
                let targets = parameter("Targets").expect("a call names its targets");
                target.calls.push(targets);
            }
            if is_task && task.ends_with("msbuild") {
                let given = inside.attributes();
                let given =
                    given.map(|given| (given.name().to_string(), given.value().to_string()));
                target.builds.push(given.collect());
            }
            if is_task && task.ends_with("onerror") {
                let targets = parameter("ExecuteTargets").expect("it names its targets");
                target.on_error.push(targets);
            }
            let written = match (element_name(group), name) {
                ("PropertyGroup" | "ItemGroup", _) => vec![name.to_string()],
                (_, "Output") => ["PropertyName", "ItemName"]
                    .into_iter()
                    .filter_map(|which| value(inside, which))
                    .collect(),
                _ => Vec::new(),
            };
            let written = written.iter().map(|name| name.trim().to_ascii_lowercase());
            target.writes.extend(written);
        }
        let name = value(node, "Name").expect("a target has a name");
        sdk.targets
            .entry(name.to_ascii_lowercase())
            .or_default()
            .push(target);
    }
}

impl Sdk {
    /// The names a list may hold, lowercase. Every property in it is one of
    /// `known`.
    fn names(&self, list: &str, known: &BTreeSet<String>) -> Vec<String> {
        let mut names = Vec::new();
        let mut open: Vec<String> = entries(list).map(str::to_string).collect();
        let mut expanded = BTreeSet::new();
        while let Some(entry) = open.pop() {
            let Some(property) = property(&entry) else {
                assert!(!entry.contains(['$', '@', '%']), "`{entry}` in `{list}`");
                names.push(entry.to_ascii_lowercase());
                continue;
            };
            assert!(known.contains(&property), "`{entry}` in `{list}`");
            if expanded.insert(property.clone()) {
                for value in self.values.get(&property).into_iter().flatten() {
                    open.extend(entries(value).map(str::to_string));
                }
            }
        }
        names
    }

    /// The targets that may start before the last of the define targets does.
    fn early(&self, assumed: &AssumedOrder) -> BTreeSet<String> {
        let lists: BTreeSet<String> = assumed
            .lists
            .iter()
            .map(|(property, _, _)| property.to_ascii_lowercase())
            .collect();
        let mut hooks: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        let build_lists = ["rebuilddependson", "cleandependson"].map(str::to_string);
        for (name, definitions) in &self.targets {
            let mut known: BTreeSet<String> = assumed
                .hook_lists
                .iter()
                .map(|property| property.to_ascii_lowercase())
                .collect();
            if name == FIRST {
                known.extend(lists.iter().chain(&build_lists).cloned());
                // What `Rebuild` runs, which it hooks on to as well: the default
                // targets, which are `Build`.
                known.insert("_projectdefaulttargets".to_string());
                known.insert("msbuildprojectdefaulttargets".to_string());
            }
            let hooked =
                |target: &'_ Target| [target.before.clone(), target.after.clone()].concat();
            for hook in &definitions.iter().flat_map(hooked).collect::<Vec<_>>() {
                for to in self.names(hook, &known) {
                    hooks.entry(to).or_default().push(name);
                }
            }
        }

        let mut open = vec!["prepareforbuild".to_string()];
        // Where a target before `PrepareForBuild` fails.
        for link in ["build", "corebuild"] {
            for list in self.targets[link]
                .iter()
                .flat_map(|target| &target.on_error)
            {
                open.extend(self.names(list, &BTreeSet::new()));
            }
        }
        for initial in &self.initial {
            open.extend(self.names(initial, &BTreeSet::new()));
        }
        for (property, link, own) in &assumed.lists {
            let values = self.values.get(&property.to_ascii_lowercase());
            for value in values.into_iter().flatten() {
                let names: Vec<&str> = entries(value).collect();
                let itself = format!("$({property})");
                let to = match link {
                    Some(link) => names.iter().position(|name| name == link),
                    None => Some(names.len()),
                };
                let extends = names.contains(&&itself[..]);
                assert!(to.is_some() || extends, "{property}: `{value}`");
                for name in &names[..to.unwrap_or(names.len())] {
                    if *name == itself {
                        // What follows is after the link too.
                        if link.is_some() {
                            break;
                        }
                        continue;
                    }
                    assert!(own.contains(name), "{property} holds `{name}`");
                    open.push(name.to_ascii_lowercase());
                }
            }
        }
        let last = "addimplicitdefineconstants";
        let mut early = BTreeSet::new();
        while let Some(name) = open.pop() {
            if !early.insert(name.clone()) {
                continue;
            }
            let definitions = self.targets.get(&name);
            for target in definitions.unwrap_or_else(|| panic!("no target `{name}`")) {
                // A project may define one that the SDK names and leaves out.
                // The evaluator looks for one in `DependsOnTargets` alone.
                let runs = target.calls.iter().chain(&target.on_error);
                let runs = runs.flat_map(|list| entries(list));
                for run in runs.filter(|run| property(run).is_none()) {
                    let beside = self.targets.get(&run.to_ascii_lowercase());
                    let beside =
                        beside.is_some_and(|all| all.iter().any(|other| other.file == target.file));
                    assert!(beside, "`{name}` in {} runs `{run}`", target.file);
                }
                open.extend(self.names(&target.depends, &lists));
                for call in target.calls.iter().chain(&target.on_error) {
                    open.extend(self.names(call, &BTreeSet::new()));
                }
            }
            for hook in hooks.get(&name).into_iter().flatten() {
                let after_the_last = name == last
                    && self.targets[*hook].iter().all(|target| {
                        let last = |to: &String| to.eq_ignore_ascii_case(last);
                        target.before.is_empty() && target.after.iter().all(last)
                    });
                if !after_the_last {
                    open.push(hook.to_string());
                }
            }
        }
        early
    }
}

/// The SDKs whose symbols are worked out.
fn modelled_sdks() -> Vec<(String, PathBuf)> {
    let mut sdks = sdk_dirs();
    sdks.retain(|(version, _)| !["8.", "9."].iter().any(|old| version.starts_with(old)));
    for var in [SDK11_ROOT_VAR, SDK11_RELEASE_ROOT_VAR] {
        let root = std::env::var_os(var).unwrap_or_else(|| panic!("{var} is unset"));
        let dir = Path::new(&root).join("sdk");
        for entry in host_fs::read_dir(&dir).expect("the install's SDKs are listed") {
            let path = entry.expect("an SDK's directory").path();
            if host_fs::metadata(path.join("MSBuild.dll")).is_ok() {
                let version = path.file_name().expect("a version").to_string_lossy();
                sdks.push((version.into_owned(), path.clone()));
            }
        }
    }
    sdks.sort();
    sdks.dedup_by(|a, b| a.0 == b.0);
    for release in ["10.", "11."] {
        let found = sdks.iter().any(|(version, _)| version.starts_with(release));
        assert!(found, "an SDK {release}x: {sdks:?}");
    }
    sdks
}

fn check(version: &str, dir: &Path) {
    let assumed = borzoi_msbuild::assumed_order();
    let lower = |names: &[&str]| -> BTreeSet<String> {
        names.iter().map(|name| name.to_ascii_lowercase()).collect()
    };
    let sdk = read(dir);
    let early = sdk.early(&assumed);
    eprintln!(
        "SDK {version}: {} targets, {} early",
        sdk.targets.len(),
        early.len()
    );
    for known in [
        FIRST,
        "getreferenceassemblypaths",
        "generatefsharptextresources",
        "postbuildevent",
        "addimplicitdefineconstants",
    ] {
        assert!(early.contains(known), "SDK {version}: {known} is early");
    }

    for late in lower(&assumed.late) {
        assert!(
            sdk.targets.contains_key(&late),
            "SDK {version} has `{late}`"
        );
        assert!(!early.contains(&late), "SDK {version}: `{late}` is late");
    }
    let define_targets = lower(&assumed.define_targets);
    let inputs = lower(&assumed.inputs);
    for name in &early {
        for target in &sdk.targets[name] {
            let at = format!("SDK {version}: `{name}` in {}", target.file);
            for element in &target.elements {
                let element = element.to_ascii_lowercase();
                // The command is the project's.
                if name == "postbuildevent" && element == "exec" {
                    continue;
                }
                assert!(
                    !["msbuild", "exec", "fsc", "csc", "vbc"]
                        .iter()
                        .any(|task| element.ends_with(task)),
                    "{at} runs {element}"
                );
            }
            for written in &target.writes {
                assert!(!written.contains(['%', '$', '@']), "{at} writes {written}");
                assert!(
                    define_targets.contains(name) || !inputs.contains(written),
                    "{at} writes {written}"
                );
            }
        }
    }

    let hook_lists = lower(&assumed.hook_lists);
    for (name, definitions) in &sdk.targets {
        for hook in definitions
            .iter()
            .flat_map(|t| t.before.iter().chain(&t.after))
        {
            // The evaluator holds the lists to late targets.
            let hook = hook.to_ascii_lowercase();
            let is_list = property(&hook).is_some_and(|list| hook_lists.contains(&list));
            let is_first = name == FIRST;
            assert!(
                is_list || is_first || !hook.contains(['$', '@', '%']),
                "SDK {version}: `{name}` hooks on to `{hook}`"
            );
        }
    }

    // What the evaluator reads from the evaluation, no target changes.
    let mut read = lower(&["_InvalidConfigurationWarning"]);
    read.extend(assumed.lists.iter().map(|list| list.0.to_ascii_lowercase()));
    for (name, target) in &sdk.targets {
        for written in target.iter().flat_map(|target| &target.writes) {
            assert!(
                !read.contains(written),
                "SDK {version}: `{name}` writes {written}"
            );
        }
    }

    let (direct, indirect) = lists_of(&sdk);
    assert!(
        direct.contains("rebuilddependson"),
        "SDK {version}: {direct:?}"
    );
    let known = lower(&assumed.lists_in_lists);
    let unknown: Vec<_> = indirect.difference(&known).collect();
    assert!(
        unknown.is_empty(),
        "SDK {version}: a list names {unknown:?}"
    );
    for late in lower(&assumed.late_lists) {
        assert!(
            direct.contains(&late),
            "SDK {version}: a target reads `{late}`"
        );
    }

    // `BuildProject` builds the project: its default targets, under its own global
    // properties, or `Build`, which they are.
    let itself = BTreeMap::from([(
        "Projects".to_string(),
        "$(MSBuildProjectFullPath)".to_string(),
    )]);
    let builds = sdk.targets.get(&assumed.whole_build.to_ascii_lowercase());
    for target in builds.expect("the SDK has it") {
        let at = format!(
            "SDK {version}: `{}` in {}",
            assumed.whole_build, target.file
        );
        let mut runs = target.calls.clone();
        runs.extend(target.builds.iter().map(|given| {
            assert_eq!(*given, itself, "{at}");
            "Build".to_string()
        }));
        runs.retain(|run| run != "ShowMsbuildWithParameter");
        assert_eq!(runs, ["Build"], "{at}");
        assert!(
            target.depends.is_empty() && target.on_error.is_empty(),
            "{at}"
        );
        assert!(target.writes.is_empty(), "{at} writes {:?}", target.writes);
        let shows = ["CallTarget", "MSBuild", "Message", "VSTestLogsTask"];
        for element in &target.elements {
            assert!(
                shows.iter().any(|known| element.ends_with(known)),
                "{at}: {element}"
            );
        }
    }
    let shown = &sdk.targets["showmsbuildwithparameter"];
    for target in shown {
        let elements = target.elements.iter();
        assert!(
            elements.clone().all(|element| element.ends_with("Message")),
            "{target:?}"
        );
    }

    // The way to the define targets.
    assert_eq!(
        sdk.default,
        BTreeSet::from(["Build".to_string()]),
        "SDK {version}"
    );
    for (link, condition) in &assumed.chain {
        // `Microsoft.Common.CrossTargeting.targets` has another `Build`, for a
        // project of several frameworks, which the evaluator tells from this one.
        let list = format!("$({link}DependsOn)");
        let is_known = |target: &Target| {
            target.depends == list && target.condition.as_deref().unwrap_or_default() == *condition
        };
        let known = sdk.targets[&link.to_ascii_lowercase()]
            .iter()
            .filter(|target| is_known(target));
        assert_eq!(known.count(), 1, "SDK {version}: {link}");
    }
}

#[test]
fn each_sdk_keeps_to_the_order_assumed() {
    let sdks = modelled_sdks();
    std::thread::scope(|scope| {
        for (version, dir) in &sdks {
            scope.spawn(move || check(version, dir));
        }
    });
}
