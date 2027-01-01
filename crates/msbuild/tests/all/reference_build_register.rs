//! Check that [`borzoi_msbuild::reference_build`] lists everything in the
//! SDK's own targets that can change how MSBuild builds a referenced project.
//!
//! For each SDK in the devshell, MSBuild writes out an F# project with all its
//! imports in place (`-preprocess`), and this test works out from that text:
//!
//! 1. **which targets run** to build the references: `ResolveProjectReferences`,
//!    the targets that it depends on, and the targets that ask to run before or
//!    after any of those;
//! 2. **which item types hold references** on the way: `ProjectReference`,
//!    every type filled from one that does, every type that a task fills
//!    after it was handed one, and every type that one of these is filled from;
//! 3. **which of the targets matter**: those that read such an item or write
//!    it in an `ItemGroup`, those with a task that fills one, those that write a
//!    property that one of these targets reads, and those that say which of
//!    them run;
//! 4. **what those read**: each item type and each property in their text, and
//!    in the defaults that the SDK gives to reference items. A target that
//!    only fills an item or writes a property counts for its own attributes and
//!    for the elements that do that, and not for the rest of its text.
//!
//! 5. **what the monikers are made from**: `TargetFrameworkMoniker` and
//!    `TargetPlatformMoniker` decide which build of a reference is picked, and
//!    the SDK writes each from other properties, outside any target. Those
//!    count as read too. We don't go back further.
//!
//! All the SDKs together must give exactly the lists in the module. So the
//! test fails when a new SDK reads something new, and when nothing reads a
//! listed name any more.
//!
//! A task gets a property only by being passed it, so nothing else can reach
//! these targets from the project, apart from metadata. A task can read any
//! metadatum by name. That's why the module lists the harmless names instead,
//! and `reference_set_msbuild_diff` in the `borzoi` crate builds each of them.

use crate::common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use borzoi_msbuild::document::{attribute, element_name, every_child, every_descendant, parse};
use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::reference_build::{
    HARMLESS_METADATA, Harmless, ITEMS, PROPERTIES, TARGETS, TASKS,
};
use borzoi_oracle_harness::BoundedCommand;
use roxmltree::Node;

/// Every SDK in the devshell, with the root of its .NET install.
fn sdks() -> Vec<(PathBuf, PathBuf)> {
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
                sdks.entry(entry.file_name())
                    .or_insert((root.clone(), entry.path()));
            }
        }
    }
    sdks.into_values().collect()
}

/// An F# project with all its imports in place, as the SDK at `sdk` writes it.
fn preprocessed(root: &Path, sdk: &Path) -> String {
    let dir = tempfile::TempDir::new().expect("a temporary directory");
    let project = dir.path().join("App.fsproj");
    std::fs::write(
        &project,
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
         <TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>",
    )
    .expect("write the project");
    let out = dir.path().join("out.xml");
    let mut command = Command::new(root.join("dotnet"));
    command.current_dir(dir.path());
    common::scrub_oracle_env(&mut command);
    command
        .env("DOTNET_ROOT", root)
        .arg("exec")
        .arg(sdk.join("dotnet.dll"))
        .args(["msbuild", "-nologo", "-nodeReuse:false"])
        .arg(format!("-preprocess:{}", out.display()))
        .arg(&project);
    BoundedCommand::new(command).run_ok(format_args!("preprocess with {}", sdk.display()));
    host_fs::read_to_string(&out).expect("read the preprocessed project")
}

/// The identifier at the start of `text`.
fn identifier(text: &str) -> &str {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    &text[..end]
}

/// The identifiers that follow `opening` in `text`, in lower case.
fn after(text: &str, opening: &str) -> BTreeSet<String> {
    text.match_indices(opening)
        .map(|(at, _)| identifier(text[at + opening.len()..].trim_start()))
        .filter(|name| !name.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

/// The properties that `text` reads.
fn properties_read(text: &str) -> BTreeSet<String> {
    after(text, "$(")
}

/// The item types that `text` names: in `@(Type…)` or `%(Type.Name)`.
fn items_named(text: &str) -> BTreeSet<String> {
    let mut names = after(text, "@(");
    for (at, _) in text.match_indices("%(") {
        let rest = text[at + 2..].trim_start();
        let name = identifier(rest);
        if rest[name.len()..].starts_with('.') {
            names.insert(name.to_ascii_lowercase());
        }
    }
    names
}

/// The metadata names that `text` reads: in `%(Name)` or `%(Type.Name)`.
fn metadata_read(text: &str) -> BTreeSet<String> {
    text.match_indices("%(")
        .map(|(at, _)| {
            let rest = text[at + 2..].trim_start();
            let name = identifier(rest);
            match rest[name.len()..].strip_prefix('.') {
                Some(metadatum) => identifier(metadatum),
                None => name,
            }
        })
        .map(str::to_ascii_lowercase)
        .collect()
}

/// All the text of `element` that MSBuild may expand: every attribute and every
/// body, its own and those inside it.
fn text_of(element: Node<'_, '_>) -> String {
    let mut out = String::new();
    for node in every_descendant(element) {
        if node.is_element() {
            for written in node.attributes() {
                out.push_str(&attribute(node, written.name()).unwrap_or_default());
                out.push('\n');
            }
        } else if node.is_text() {
            out.push_str(&borzoi_msbuild::document::text(node).unwrap_or_default());
            out.push('\n');
        }
    }
    out
}

/// The attributes of `element` itself.
fn attributes_of(element: Node<'_, '_>) -> String {
    element
        .attributes()
        .map(|written| attribute(element, written.name()).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n")
}

fn children<'a, 'input: 'a>(element: Node<'a, 'input>) -> impl Iterator<Item = Node<'a, 'input>> {
    every_child(element).filter(Node::is_element)
}

fn lower(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// What one SDK's targets read and touch while they build references.
#[derive(Debug, Default, PartialEq, Eq)]
struct Register {
    properties: BTreeSet<String>,
    /// The item types that hold no reference, and that are read to fill one
    /// that does.
    other_items: BTreeSet<String>,
    metadata: BTreeSet<String>,
    targets: BTreeSet<String>,
    items: BTreeSet<String>,
    tasks: BTreeSet<String>,
    /// The properties that the SDK writes outside a target.
    evaluated: BTreeSet<String>,
    /// The properties that restore records for each framework.
    restored: BTreeSet<String>,
}

/// Every target of `root`, by its lower-case name. The last definition wins.
fn targets_of<'a, 'input: 'a>(root: Node<'a, 'input>) -> BTreeMap<String, Node<'a, 'input>> {
    every_descendant(root)
        .filter(|node| node.is_element() && element_name(*node) == "Target")
        .filter_map(|node| Some((lower(&attribute(node, "Name")?), node)))
        .collect()
}

/// The target names in `list`, following each `$(Property)` to everything that
/// the SDK ever writes to it.
fn target_list(list: &str, written: &BTreeMap<String, Vec<String>>) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut work = vec![list.to_owned()];
    while let Some(list) = work.pop() {
        for name in list.split(';').map(str::trim).filter(|n| !n.is_empty()) {
            if let Some(property) = name.strip_prefix("$(").and_then(|n| n.strip_suffix(')')) {
                if seen.insert(lower(property)) {
                    work.extend(written.get(&lower(property)).cloned().unwrap_or_default());
                }
            } else {
                names.insert(lower(name));
            }
        }
    }
    names
}

fn register(xml: &str) -> Register {
    let document = parse(xml).expect("the preprocessed project parses");
    let root = document.root_element();
    let in_target = |node: Node<'_, '_>| {
        node.ancestors()
            .any(|a| a.is_element() && element_name(a) == "Target")
    };
    let mut written: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut evaluated = BTreeSet::new();
    for group in every_descendant(root)
        .filter(|node| node.is_element() && element_name(*node) == "PropertyGroup")
    {
        for property in children(group) {
            let name = lower(element_name(property));
            if !in_target(group) {
                evaluated.insert(name.clone());
            }
            written.entry(name).or_default().push(text_of(property));
        }
    }
    let targets = targets_of(root);
    let depends = |target: Node<'_, '_>, attributes: &[&str]| -> BTreeSet<String> {
        attributes
            .iter()
            .filter_map(|name| attribute(target, name))
            .flat_map(|list| target_list(&list, &written))
            .collect()
    };

    // 1. The targets that run.
    let mut running: BTreeSet<String> = BTreeSet::new();
    let mut work = vec!["resolveprojectreferences".to_owned()];
    while let Some(name) = work.pop() {
        let Some(target) = targets.get(&name) else {
            continue;
        };
        if !running.insert(name.clone()) {
            continue;
        }
        work.extend(depends(*target, &["DependsOnTargets"]));
        work.extend(
            targets
                .iter()
                .filter(|(_, other)| {
                    depends(**other, &["BeforeTargets", "AfterTargets"]).contains(&name)
                })
                .map(|(other, _)| other.clone()),
        );
    }

    // 2. The item types that hold references.
    let mut items = BTreeSet::from(["projectreference".to_owned()]);
    loop {
        let before = items.len();
        for name in &running {
            for child in children(targets[name]) {
                match element_name(child) {
                    "PropertyGroup" => {}
                    "ItemGroup" => {
                        for item in children(child) {
                            let named = items_named(&(attributes_of(child) + &text_of(item)));
                            if !named.is_disjoint(&items) {
                                items.insert(lower(element_name(item)));
                            }
                        }
                    }
                    _ if !items_named(&attributes_of(child)).is_disjoint(&items) => {
                        for output in children(child) {
                            // The one computed name is the reference's own
                            // `OutputItemType`.
                            if let Some(item) = attribute(output, "ItemName")
                                && !item.contains("%(")
                            {
                                items.insert(lower(&item));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // And back: what one of these is filled from.
        let filled_from: BTreeSet<String> = running
            .iter()
            .flat_map(|name| children(targets[name]))
            .filter(|child| element_name(*child) == "ItemGroup")
            .flat_map(children)
            .filter(|item| items.contains(&lower(element_name(*item))))
            .filter_map(|item| attribute(item, "Include"))
            .flat_map(|include| items_named(&include))
            .collect();
        items.extend(filled_from);
        if items.len() == before {
            break;
        }
    }

    // 3. The targets that matter: some for their whole text, and others for
    //    their attributes and a few of the elements in them.
    let outputs = |child: Node<'_, '_>, attribute_name: &str| -> BTreeSet<String> {
        children(child)
            .filter(|output| element_name(*output) == "Output")
            .filter_map(|output| attribute(output, attribute_name))
            .map(|name| lower(&name))
            .collect()
    };
    let writes = |child: Node<'_, '_>| -> BTreeSet<String> {
        if element_name(child) == "PropertyGroup" {
            children(child).map(|p| lower(element_name(p))).collect()
        } else {
            outputs(child, "PropertyName")
        }
    };
    let touches = |target: Node<'_, '_>| {
        !items_named(&text_of(target)).is_disjoint(&items)
            || children(target)
                .filter(|child| element_name(*child) == "ItemGroup")
                .flat_map(children)
                .any(|item| items.contains(&lower(element_name(item))))
    };
    let whole: BTreeSet<String> = running
        .iter()
        .filter(|name| touches(targets[*name]))
        .cloned()
        .collect();
    let mut matter = whole.clone();
    // Each by its target and its place there.
    let mut parts: BTreeSet<(String, usize)> = BTreeSet::new();
    for name in running.difference(&whole) {
        for (at, child) in children(targets[name]).enumerate() {
            if !outputs(child, "ItemName").is_disjoint(&items) {
                parts.insert((name.clone(), at));
                matter.insert(name.clone());
            }
        }
    }
    let part = |(name, at): &(String, usize)| -> Node<'_, '_> {
        children(targets[name])
            .nth(*at)
            .expect("a part of a target")
    };
    let texts_of = |matter: &BTreeSet<String>, parts: &BTreeSet<(String, usize)>| -> Vec<String> {
        matter
            .iter()
            .map(|name| {
                if whole.contains(name) {
                    text_of(targets[name])
                } else {
                    attributes_of(targets[name])
                }
            })
            .chain(parts.iter().map(|at| text_of(part(at))))
            .collect()
    };
    loop {
        let before = (matter.len(), parts.len());
        let read: BTreeSet<String> = texts_of(&matter, &parts)
            .iter()
            .flat_map(|text| properties_read(text))
            .collect();
        for name in running.difference(&whole) {
            for (at, child) in children(targets[name]).enumerate() {
                if !writes(child).is_disjoint(&read) {
                    parts.insert((name.clone(), at));
                    matter.insert(name.clone());
                }
            }
            if !depends(targets[name], &["DependsOnTargets"]).is_disjoint(&matter) {
                matter.insert(name.clone());
            }
        }
        if (matter.len(), parts.len()) == before {
            break;
        }
    }

    // 4. What those read.
    let other_items = parts
        .iter()
        .flat_map(|at| items_named(&text_of(part(at))))
        .filter(|item| !items.contains(item))
        .collect();
    let mut texts = texts_of(&matter, &parts);
    texts.extend(
        every_descendant(root)
            .filter(|node| node.is_element() && element_name(*node) == "ItemDefinitionGroup")
            .flat_map(children)
            .filter(|definition| items.contains(&lower(element_name(*definition))))
            .map(text_of),
    );
    texts.extend(
        every_descendant(root)
            .filter(|node| node.is_element() && element_name(*node) == "PropertyGroup")
            .filter(|group| !in_target(*group))
            .flat_map(children)
            .filter(|property| {
                ["TargetFrameworkMoniker", "TargetPlatformMoniker"]
                    .contains(&element_name(*property))
            })
            .map(text_of),
    );
    let restored = targets
        .get("_generateprojectrestoregraphperframework")
        .map(|target| properties_read(&text_of(*target)))
        .expect("NuGet records each framework in this target");
    Register {
        properties: texts.iter().flat_map(|t| properties_read(t)).collect(),
        metadata: texts.iter().flat_map(|t| metadata_read(t)).collect(),
        tasks: whole
            .iter()
            .flat_map(|name| children(targets[name]))
            .chain(parts.iter().map(part))
            .map(|child| lower(element_name(child)))
            .filter(|name| name != "propertygroup" && name != "itemgroup")
            .collect(),
        other_items,
        items: whole
            .iter()
            .flat_map(|name| items_named(&text_of(targets[name])))
            .collect(),
        targets: matter,
        evaluated,
        restored,
    }
}

/// The items that hold no reference, and that the SDK reads all the same to
/// make those that do. `ResolvePackageAssets` finds the projects behind the
/// references in `project.assets.json`, and is handed these for its answers
/// about packages. The others say which of those packages the SDK itself added.
const OTHER_ITEMS: &[&str] = &[
    "ExpectedPlatformPackages",
    "PackageReference",
    "RuntimeFramework",
    "_CodeAnalysisIdentity",
    "_PackAsToolShimRuntimeIdentifiers",
    "_PackageReferenceToRemove",
];

fn listed(names: &[&str]) -> BTreeSet<String> {
    let set: BTreeSet<String> = names.iter().map(|name| lower(name)).collect();
    assert_eq!(set.len(), names.len(), "a name is listed twice: {names:?}");
    set
}

#[test]
fn the_lists_hold_what_every_sdks_targets_read() {
    let sdks = sdks();
    assert!(sdks.len() >= 6, "the devshell's SDKs: {sdks:?}");
    let registers: Vec<Register> = std::thread::scope(|scope| {
        let runs: Vec<_> = sdks
            .iter()
            .map(|(root, sdk)| scope.spawn(|| register(&preprocessed(root, sdk))))
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("an SDK's targets are read"))
            .collect()
    });
    let all = |of: fn(&Register) -> &BTreeSet<String>| -> BTreeSet<String> {
        registers.iter().flat_map(|r| of(r).clone()).collect()
    };
    let properties: Vec<&str> = PROPERTIES.iter().map(|(name, _)| *name).collect();
    for (what, ours, theirs) in [
        ("PROPERTIES", &*properties, all(|r| &r.properties)),
        ("TARGETS", TARGETS, all(|r| &r.targets)),
        ("ITEMS", ITEMS, all(|r| &r.items)),
        ("TASKS", TASKS, all(|r| &r.tasks)),
        ("OTHER_ITEMS", OTHER_ITEMS, all(|r| &r.other_items)),
    ] {
        let ours = listed(ours);
        let unlisted: Vec<_> = theirs.difference(&ours).collect();
        let unread: Vec<_> = ours.difference(&theirs).collect();
        assert!(
            unlisted.is_empty() && unread.is_empty(),
            "{what}: an SDK reads {unlisted:?}, which we don't list, and none reads {unread:?}"
        );
    }

    let harmless = listed(HARMLESS_METADATA);
    let read = all(|r| &r.metadata);
    assert!(
        harmless.is_disjoint(&read),
        "the targets read metadata that we call harmless: {:?}",
        harmless.intersection(&read).collect::<Vec<_>>()
    );

    for ((_, sdk), register) in sdks.iter().zip(&registers) {
        for (name, harmless) in PROPERTIES {
            let name = lower(name);
            match harmless {
                // Otherwise every project would seem to set it.
                Harmless::Unset | Harmless::UnsetOrFalse => assert!(
                    !register.evaluated.contains(&name),
                    "{}: the SDK sets {name} itself, so it's never unset",
                    sdk.display()
                ),
                Harmless::SameAsTargetFrameworkMoniker => assert!(
                    register.restored.contains("targetframeworkmoniker"),
                    "{}: restore doesn't record the moniker",
                    sdk.display()
                ),
                Harmless::OutsideATarget => assert_eq!(
                    name, "targetframework",
                    "restore may read another value of this one than the build, which goes on"
                ),
                Harmless::WrittenBySdkAlone
                | Harmless::WrittenBySdkOrRestore
                | Harmless::NotTen
                | Harmless::Always(_) => {}
            }
        }
    }
}
