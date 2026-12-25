//! Whether a project's own targets leave alone the order in which the SDK runs
//! its own, up to the ones that add the framework's symbols
//! ([`super::framework_defines`]).
//!
//! `AddImplicitDefineConstants` adds them after `PrepareForBuild`. A compile
//! that starts before then is handed none of them, and one of the SDK's targets
//! run sooner than the SDK runs it may change what they are. Left to itself, the
//! SDK does neither. That is taken as given here, and `sdk_running_order` (in the
//! tests) holds each installed SDK's text to it. So the symbols are known only
//! where nothing outside the SDK may start one of the SDK's targets before then:
//!
//! - Each list the SDK reads its early targets from ([`LISTS`]) holds the SDK's
//!   own targets and, besides, only ones from outside it. A target may only
//!   extend one.
//! - What a document outside the SDK gives any other list that the SDK's targets
//!   read, but the ones known to be read late ([`LATE_LISTS`]), is only that list and
//!   targets from outside, which may so start early: a rebuild reads some of them
//!   first, as does packing.
//! - The build is of `Build`, which is not skipped: a target whose condition is
//!   false runs its hooks and none of what it depends on.
//! - None of the SDK's targets that run by then is replaced, but `BeforeBuild`,
//!   which is there to be; nor are those that lead there ([`CHAIN`]) by others of
//!   the SDK's.
//! - A target from outside that may start by then names no target of the SDK's
//!   to run but [`WHOLE_BUILD`], and is not one that a target of the SDK's hooks on to. One hooked on
//!   to a target of the SDK's may, unless that is known to start later
//!   ([`LATE`]); so may what such a target runs, and what hooks on to it.
//!
//! What a document outside the SDK says is not interpreted. A list of targets
//! there is literal ([`literal_list`]) or declines, and an element that may be a
//! task that runs targets declines unless each of its attributes is one of
//! [`CALL_ATTRIBUTES`].
//!
//! A task that runs targets by other means (`Exec` of a `dotnet build`, or a task
//! of a package's that asks the engine) is not seen. Nor is what another project
//! does that a target outside the SDK builds, which may build this one again, or
//! what this project does when built under other global properties (both accepted
//! gaps:
//! [`ParsedProject::define_constants`](crate::ParsedProject::define_constants)).
//!
//! `target_order_diff` holds the answer to the symbols real builds compile with.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use roxmltree::Node;

use super::loader::{attribute_names, qname};
use super::property_reads::{PropertyRead, PropertyReads};
use crate::ForeignDefinitions;
use crate::document::{attribute, element_name, every_child};

/// A property the SDK reads a list of early targets from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct List {
    pub(crate) property: &'static str,
    /// The target in it past which no name matters: what follows starts later.
    pub(crate) link: Option<&'static str>,
    /// The names the SDK gives it, up to there.
    pub(crate) own: &'static [&'static str],
}

pub(crate) const LISTS: [List; 6] = [
    List {
        property: "BuildDependsOn",
        link: Some("CoreBuild"),
        own: &["BeforeBuild"],
    },
    List {
        property: "CoreBuildDependsOn",
        link: Some("PrepareForBuild"),
        own: &["_CheckForBuildWithNoBuild", "BuildOnlySettings"],
    },
    List {
        property: "PrepareForBuildDependsOn",
        link: None,
        own: &[
            "GetFrameworkPaths",
            "GetReferenceAssemblyPaths",
            "AssignLinkMetadata",
            "ResolveRazorGenerateInputs",
        ],
    },
    List {
        property: "GetFrameworkPathsDependsOn",
        link: None,
        own: &[],
    },
    List {
        property: "GetReferenceAssemblyPathsDependsOn",
        link: None,
        own: &[],
    },
    // What `CoreBuild` runs where a target fails, as one may before
    // `PrepareForBuild`.
    List {
        property: "PostBuildEventDependsOn",
        link: None,
        own: &[],
    },
];

/// The lists that the SDK's targets take from a property and that start after
/// `AddImplicitDefineConstants` under every command that compiles
/// (`late_targets_diff`). Any other the SDK's targets name, [`LISTS`] aside, may be
/// read before: `Rebuild` runs `$(RebuildDependsOn)`, and `Pack` `$(PackDependsOn)`.
/// These are the ones that projects and packages add to; one left out only declines.
pub(crate) const LATE_LISTS: [&str; 5] = [
    "CompileDependsOn",
    "CoreCompileDependsOn",
    "GetPackageVersionDependsOn",
    "TargetsForTfmSpecificBuildOutput",
    "TargetsForTfmSpecificContentInPackage",
];

/// The properties that the SDK's own values of its lists name, and none of its
/// targets does (`$(BeforePack)`, in `PackDependsOn`).
pub(crate) const LISTS_IN_LISTS: [&str; 16] = [
    "BeforePack",
    "CommonOutputGroupsDependsOn",
    "CustomCollectWatchItems",
    "MSBuildProjectDefaultTargets",
    "PublishProtocolProviderTargets",
    "_BeforePublishNoBuildTargets",
    "_DotNetPublishComputeFiles",
    "_DotNetPublishCopyFiles",
    "_DotNetPublishFiles",
    "_DotNetPublishTransformFiles",
    "_ProjectDataBuildInnerTargets",
    "_ProjectDataBuildUnsupportedTargets",
    "_ProjectDefaultTargets",
    "_RecursiveTargetForContentCopying",
    "_ResolveProjectReferencesTargetName",
    "_TargetsThatPrepareProjectReferences",
];

/// The properties by which the SDK says what one of its targets hooks on to:
/// each must name targets of [`LATE`]. (`_CheckForInvalidConfigurationAndPlatform`
/// hooks on to other lists, and is an early target already.)
pub(crate) const HOOK_LISTS: [&str; 5] = [
    "_AfterSdkPublishDependsOn",
    "_GenerateSourceLinkFileBeforeTargets",
    "_HandlePackageFileConflictsAfter",
    "_HandlePackageFileConflictsBefore",
    "_ProjectDataMergeAfterTargets",
];

/// Targets of the SDK's that start after `AddImplicitDefineConstants`, or not at
/// all, unless something outside the SDK starts them. They are those that
/// packages hook on to or replace; one left out only declines. None is one that
/// the SDK runs where another fails (`OnError`), as `PostBuildEvent` is, nor one that
/// a command which compiles starts sooner than a plain build does: a rebuild cleans
/// first, and `Clean` runs `ResolvePackageAssets` (`late_targets_diff`).
pub(crate) const LATE: [&str; 25] = [
    "AfterBuild",
    "AfterCompile",
    "AfterPublish",
    "BeforeCompile",
    "Build",
    "Compile",
    "ComputeFilesToPublish",
    "ComputeResolvedFilesToPublishList",
    "CopyFilesToOutputDirectory",
    "CoreBuild",
    "CoreCompile",
    "GenerateMSBuildEditorConfigFileCore",
    "GenerateNuspec",
    "InitializeSourceControlInformation",
    "Pack",
    "PrepareForRun",
    "PrepareResources",
    "Publish",
    "Rebuild",
    "ResolveAssemblyReferences",
    "ResolveProjectReferences",
    "ResolveReferences",
    "Test",
    "_GetPackageFiles",
    "_TestRunStart",
];

/// The target of the SDK's by which `VSTest` builds the project: it runs the default
/// targets, as a build does, and nothing of its own. A target from outside may start
/// it at any time. Test packages have one do so before `VSTest`.
pub(crate) const WHOLE_BUILD: &str = "BuildProject";

/// The targets that lead to the define targets, each with its condition: it depends
/// on the list `$(<name>DependsOn)`. One that is another, as the `Build` of
/// `Microsoft.Common.CrossTargeting.targets` is, need not lead there.
pub(crate) const CHAIN: [(&str, &str); 3] = [
    ("Build", " '$(_InvalidConfigurationWarning)' != 'true' "),
    ("CoreBuild", ""),
    ("PrepareForBuild", ""),
];

/// The one early target of the SDK's that a project may replace.
pub(super) const REPLACEABLE: &str = "BeforeBuild";

/// The property that skips `Build`.
pub(super) const SKIPS_BUILD: &str = "_InvalidConfigurationWarning";

/// The attributes an element outside the SDK that may run targets can have:
/// the lists it runs, and ones that change neither what they mean nor what
/// they hold.
const CALL_ATTRIBUTES: [&str; 8] = [
    "BuildInParallel",
    "Condition",
    "ContinueOnError",
    "ExecuteTargets",
    "Projects",
    "Properties",
    "RemoveProperties",
    "Targets",
];

/// Lists of targets as written, each `None` where it is not read.
type Written = Vec<Option<String>>;

/// What one `<Target>` outside the SDK says of when it runs and what it runs.
#[derive(Clone, Debug)]
pub(super) struct Outside {
    pub(super) file: PathBuf,
    /// The name, lowercase.
    pub(super) name: String,
    /// The name as its document has it.
    pub(super) written: String,
    /// The names of the elements in it, as MSBuild reads them.
    pub(super) elements: Vec<String>,
    hooks: Written,
    runs: Written,
    /// What it depends on, of `runs`.
    depends: Written,
}

/// The targets that documents outside the SDK define, by when they may start.
struct Outsiders<'a> {
    /// Those that no target of the SDK's is, by name.
    own: BTreeMap<&'a str, Vec<&'a Outside>>,
    /// What hooks on to each name but those of [`LATE`].
    hooked: BTreeMap<String, Vec<&'a str>>,
    /// The names that may start early.
    early: Vec<String>,
}

/// The targets the walk met.
#[derive(Clone, Debug, Default)]
pub(super) struct TargetOrder {
    outside: Vec<Outside>,
    /// The names of the SDK's, lowercase.
    sdk: BTreeSet<String>,
    /// The names, lowercase, that the SDK's targets hook on to.
    sdk_hooks: BTreeSet<String>,
    /// The names, lowercase, that the SDK's targets depend on.
    sdk_runs: BTreeSet<String>,
    /// The properties they take such names from, as they spell them, by their names
    /// in lowercase.
    sdk_lists: BTreeMap<String, String>,
    /// The `InitialTargets` of each document outside the SDK, which run before
    /// anything.
    initial: Vec<String>,
    /// Every document's `DefaultTargets`, the first of which a build runs.
    default: Vec<String>,
    /// Whether the last definition of each of [`CHAIN`], which is the one MSBuild
    /// keeps, is the one given there.
    is_chain: [bool; 3],
}

/// The names in `list`, lowercase and in order, where each is made of ASCII
/// letters, digits, `_`, `.` and `-`: one that no expansion or escape is part
/// of, and that MSBuild compares as itself, case aside.
pub(crate) fn literal_list(list: &str) -> Option<Vec<String>> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte);
    list.split(';')
        .map(|name| name.trim_matches([' ', '\t', '\r', '\n']))
        .filter(|name| !name.is_empty())
        .map(|name| name.bytes().all(plain).then(|| name.to_ascii_lowercase()))
        .collect()
}

fn among(names: &[&str], name: &str) -> bool {
    names.iter().any(|known| known.eq_ignore_ascii_case(name))
}

/// The names in every one of `lists`, where each is read.
fn all_names(lists: &Written) -> Option<Vec<String>> {
    let lists: Option<Vec<_>> = lists
        .iter()
        .map(|list| literal_list(list.as_deref()?))
        .collect();
    Some(lists?.concat())
}

impl TargetOrder {
    /// Record a `<Target>` named `written`, which `outside`, a file outside the SDK,
    /// defines, or one of the SDK's.
    pub(super) fn record(&mut self, written: &str, node: Node<'_, '_>, outside: Option<&Path>) {
        let list = |name: &str| attribute(node, name).map(|list| list.into_owned());
        let hooks = [list("BeforeTargets"), list("AfterTargets")];
        let link = CHAIN
            .iter()
            .position(|(link, _)| link.eq_ignore_ascii_case(written));
        if let Some(link) = link {
            let (known, condition) = CHAIN[link];
            self.is_chain[link] = outside.is_none()
                && list("DependsOnTargets") == Some(format!("$({known}DependsOn)"))
                && list("Condition").unwrap_or_default() == condition;
        }
        let name = written.to_ascii_lowercase();
        let Some(file) = outside else {
            self.sdk.insert(name);
            let names = |list: &String| {
                let names = list.split(';').map(|name| name.trim().to_ascii_lowercase());
                names.collect::<Vec<_>>()
            };
            self.sdk_hooks
                .extend(hooks.iter().flatten().flat_map(names));
            let depends = list("DependsOnTargets");
            self.sdk_runs.extend(depends.iter().flat_map(names));
            for entry in depends.iter().flat_map(|list| list.split("$(").skip(1)) {
                let property = entry.split(')').next().unwrap_or_default();
                let (key, property) = (property.to_ascii_lowercase(), property.to_string());
                self.sdk_lists.insert(key, property);
            }
            return;
        };
        let depends: Written = list("DependsOnTargets").into_iter().map(Some).collect();
        let mut runs = depends.clone();
        let mut elements = Vec::new();
        for task in every_child(node).filter(Node::is_element) {
            elements.push(qname(task).to_string());
            runs.extend(calls(task));
        }
        self.outside.push(Outside {
            file: file.to_path_buf(),
            name,
            written: written.to_string(),
            elements,
            hooks: hooks.into_iter().flatten().map(Some).collect(),
            runs,
            depends,
        });
    }

    /// Record the root element of a document `outside` the SDK, or of one of the
    /// SDK's.
    pub(super) fn record_document(&mut self, root: Node<'_, '_>, outside: bool) {
        if outside {
            let initial = attribute(root, "InitialTargets");
            self.initial.extend(initial.map(|list| list.into_owned()));
        }
        let default = attribute(root, "DefaultTargets");
        self.default.extend(default.map(|list| list.into_owned()));
    }

    /// The names of the targets outside the SDK that may start before its define
    /// targets have run, [`REPLACEABLE`] aside, where the SDK's up to those run as
    /// the SDK has them run. `None` where they are not known to. `written` is what the
    /// documents outside the SDK define.
    pub(super) fn started_early(
        &self,
        written: [&ForeignDefinitions; 2],
        reads: &PropertyReads,
    ) -> Option<BTreeSet<String>> {
        (self.is_chain == [true; 3]).then_some(())?;
        let may_skip = written
            .iter()
            .any(|written| written.names_property_at_build_time(SKIPS_BUILD));
        (!may_skip && reads.read(SKIPS_BUILD) == PropertyRead::Unset).then_some(())?;

        let mut outsiders = self.outsiders()?;
        for list in &LISTS {
            let mut names = evaluated(reads, list.property)?;
            if let Some(link) = list.link {
                let at = names.iter().position(|n| n.eq_ignore_ascii_case(link))?;
                names.truncate(at);
            }
            // One that the SDK leaves undefined here is the project's to define.
            let sdk_s = |name: &String| among(list.own, name) && self.sdk.contains(name);
            let added = names.into_iter().filter(|name| !sdk_s(name));
            outsiders.early.extend(added);
            let property = list.property.to_ascii_lowercase();
            for written in written {
                if let Some(added) = written.build_time_list(&property) {
                    outsiders.early.extend(added?.iter().cloned());
                }
            }
        }
        for name in self.other_lists() {
            let name = name.to_ascii_lowercase();
            for written in written {
                if let Some(added) = written.written_list(&name) {
                    outsiders.early.extend(added?.iter().cloned());
                }
            }
        }
        self.started(&outsiders, reads)
    }

    /// The properties that the SDK's targets may take a list from before its define
    /// targets have run, [`LISTS`] aside.
    pub(super) fn other_lists(&self) -> impl Iterator<Item = &str> {
        let lists = self.sdk_lists.values().map(String::as_str);
        let known = LISTS.map(|list| list.property);
        lists
            .chain(LISTS_IN_LISTS)
            .filter(move |name| !among(&known, name) && !among(&LATE_LISTS, name))
    }

    /// The targets that documents outside the SDK define.
    pub(super) fn outside_targets(&self) -> impl Iterator<Item = &Outside> {
        self.outside.iter()
    }

    /// Whether the SDK defines `name` (lowercase).
    pub(super) fn is_the_sdk_s_target(&self, name: &str) -> bool {
        self.sdk.contains(name)
    }

    /// Whether every target `target` depends on is one that a document outside the
    /// SDK defines, and the SDK does not.
    pub(super) fn depends_on_outsiders(&self, target: &Outside) -> bool {
        let is_outside = |name: &String| {
            !self.sdk.contains(name) && self.outside.iter().any(|other| other.name == *name)
        };
        all_names(&target.depends).is_some_and(|names| names.iter().all(is_outside))
    }

    /// The targets outside the SDK, where a build runs `Build` and none is one of
    /// the SDK's that may start early, but [`REPLACEABLE`], which does.
    fn outsiders(&self) -> Option<Outsiders<'_>> {
        for default in &self.default {
            (literal_list(default)? == ["build"]).then_some(())?;
        }
        let mut own: BTreeMap<&str, Vec<&Outside>> = BTreeMap::new();
        let mut hooked: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        let mut early: Vec<String> = self
            .initial
            .iter()
            .map(|list| literal_list(list))
            .collect::<Option<Vec<_>>>()?
            .concat();
        for target in &self.outside {
            let name = &target.name[..];
            // A name that is not literal may be that of a target a literal list
            // names.
            (literal_list(name)? == [name]).then_some(())?;
            let is_late = among(&LATE, name);
            let hooks = all_names(&target.hooks)?;
            // The SDK starts this one whether or not anything else does.
            if name.eq_ignore_ascii_case(REPLACEABLE) {
                early.extend(all_names(&target.runs)?);
                continue;
            }
            if self.sdk.contains(name) && !is_late {
                return None;
            }
            if !is_late {
                own.entry(name).or_default().push(target);
            }
            for to in hooks.into_iter().filter(|to| !among(&LATE, to)) {
                hooked.entry(to).or_default().push(name);
            }
        }
        // A target that only documents outside the SDK define starts as they have
        // it, and what hooks on to it no sooner than it may. Any other name may be
        // that of an early target.
        for (to, hooks) in &hooked {
            if !own.contains_key(&to[..]) {
                early.extend(hooks.iter().map(|name| name.to_string()));
            }
        }
        // One that a target of the SDK's depends on, and that the SDK leaves
        // undefined here, starts as that one does.
        let run = own.keys().filter(|name| self.sdk_runs.contains(**name));
        early.extend(run.map(|name| name.to_string()));
        Some(Outsiders { own, hooked, early })
    }

    /// The names of the targets outside the SDK that start early, or `None` where
    /// one may start one of the SDK's.
    fn started(
        &self,
        outsiders: &Outsiders<'_>,
        reads: &PropertyReads,
    ) -> Option<BTreeSet<String>> {
        for property in HOOK_LISTS {
            let hooks = evaluated(reads, property)?;
            hooks.iter().all(|name| among(&LATE, name)).then_some(())?;
        }
        let Outsiders { own, hooked, early } = outsiders;
        let mut early = early.clone();
        let mut started = BTreeSet::new();
        while let Some(name) = early.pop() {
            if name.eq_ignore_ascii_case(WHOLE_BUILD) && !own.contains_key(&name[..]) {
                continue;
            }
            if self.sdk.contains(&name) || among(&LATE, &name) {
                return None;
            }
            // One that no one defines starts nothing here: it is another
            // project's, or MSBuild refuses it.
            let Some(definitions) = own.get(&name[..]) else {
                continue;
            };
            if self.sdk_hooks.contains(&name) {
                return None;
            }
            if !started.insert(name.clone()) {
                continue;
            }
            for target in definitions {
                early.extend(all_names(&target.runs)?);
            }
            let hooks = hooked.get(&name).into_iter().flatten();
            early.extend(hooks.map(|name| name.to_string()));
        }
        Some(started)
    }
}

/// The names in the list `property` has from the evaluation, where it is literal.
fn evaluated(reads: &PropertyReads, property: &str) -> Option<Vec<String>> {
    match reads.read(property) {
        PropertyRead::Unset => Some(Vec::new()),
        PropertyRead::Value(value) => literal_list(&value),
        _ => None,
    }
}

/// Whether `node`, a child of a target, may be the task `task` (lowercase). MSBuild
/// finds one by the end of its name, in any case.
fn is_task(node: Node<'_, '_>, task: &str) -> bool {
    let name = element_name(node).to_ascii_lowercase();
    name.ends_with(task)
}

/// The lists that `node`, a child of a target outside the SDK, may run.
fn calls(node: Node<'_, '_>) -> Written {
    let tasks = ["calltarget", "msbuild", "onerror"];
    if !tasks.iter().any(|task| is_task(node, task)) {
        return Vec::new();
    }
    let known = |name: &&str| CALL_ATTRIBUTES.contains(name);
    let lists: Written = ["Targets", "ExecuteTargets"]
        .into_iter()
        .filter_map(|name| attribute(node, name))
        .map(|list| Some(list.into_owned()))
        .collect();
    // One that names no targets builds a project's default ones.
    let names_some = |list: &Option<String>| {
        let names = list.as_deref().and_then(literal_list);
        names.is_some_and(|names| !names.is_empty())
    };
    if lists.is_empty() || !lists.iter().all(names_some) || !attribute_names(node).iter().all(known)
    {
        return vec![None];
    }
    lists
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::msbuild_children;

    /// Whether the SDK's order is kept with these `extra` targets outside the SDK,
    /// in a document whose root has the attributes `root`, and the lists of an
    /// ordinary project but for `properties`.
    fn kept(root: &str, extra: &str, properties: &[(&str, &str)]) -> bool {
        const SDK: &str = r#"
            <Target Name="Build" Condition=" '$(_InvalidConfigurationWarning)' != 'true' "
                    DependsOnTargets="$(BuildDependsOn)" />
            <Target Name="CoreBuild" DependsOnTargets="$(CoreBuildDependsOn)" />
            <Target Name="PrepareForBuild" DependsOnTargets="$(PrepareForBuildDependsOn)" />
            <Target Name="BeforeBuild" />
            <Target Name="GetFrameworkPaths" />
            <Target Name="Compile" DependsOnTargets="CoreCompile" />
            <Target Name="CoreCompile" />
            <Target Name="Warn" AfterTargets="GetFrameworkPaths" DependsOnTargets=" Left ;Compile"
                    Condition="false" />
            <Target Name="Resolve" AfterTargets=" Store ;Compile" />"#;
        let mut order = TargetOrder::default();
        let mut foreign = ForeignDefinitions::default();
        let sdk_root = r#"DefaultTargets="Build""#;
        for (root, source, outside) in [(sdk_root, SDK, false), (root, extra, true)] {
            let source = format!("<Project {root}>{source}</Project>");
            let document = crate::document::parse(&source).unwrap();
            let root = document.root_element();
            if outside {
                foreign.record_document(root, Path::new("p"));
            }
            order.record_document(root, outside);
            for node in msbuild_children(root) {
                if let Some(name) = attribute(node, "Name") {
                    order.record(&name, node, outside.then_some(Path::new("p")));
                }
            }
        }
        let mut all = vec![
            ("BuildDependsOn", "BeforeBuild; CoreBuild; AfterBuild"),
            (
                "CoreBuildDependsOn",
                "_CheckForBuildWithNoBuild;BuildOnlySettings;PrepareForBuild;Compile",
            ),
            ("PrepareForBuildDependsOn", ";GetFrameworkPaths"),
            ("_GenerateSourceLinkFileBeforeTargets", "CoreCompile"),
        ];
        all.extend(properties);
        let reads = PropertyReads {
            named: all
                .iter()
                .map(|(name, value)| {
                    let read = PropertyRead::Value(value.to_string());
                    (name.to_ascii_lowercase(), read)
                })
                .collect(),
            ..PropertyReads::default()
        };
        order
            .started_early([&foreign, &ForeignDefinitions::default()], &reads)
            .is_some()
    }

    #[test]
    fn a_target_outside_the_sdk_leaves_its_order_alone_or_declines() {
        for extra in [
            "",
            // Late ones may run anything.
            r#"<Target Name="T" AfterTargets="Build" DependsOnTargets="Compile;$(X)" />"#,
            r#"<Target Name="T" BeforeTargets="Build;corebuild" DependsOnTargets="Compile" />"#,
            r#"<Target Name="T" BeforeTargets="CoreCompile"><MSBuild Projects="@(X)" /></Target>"#,
            // As may one that nothing runs.
            r#"<Target Name="T" DependsOnTargets="Compile" />"#,
            // A property is no task.
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><PropertyGroup>
               <ContinueOnError>true</ContinueOnError></PropertyGroup></Target>"#,
            // Early ones run targets from outside the SDK.
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><CallTarget Targets="U" /></Target>
               <Target Name="U"><MSBuild Projects="@(X)" Targets="T" /></Target>"#,
            r#"<Target Name="T"><PropertyGroup><PrepareForBuildDependsOn>
               U;$(PrepareForBuildDependsOn)</PrepareForBuildDependsOn></PropertyGroup></Target>
               <Target Name="U" />"#,
            // Or another project's, as `Nerdbank.GitVersioning` does.
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><MSBuild Projects="@(X)"
               RemoveProperties="%(X.Remove)" Targets="Absent;Another" /></Target>"#,
            // One hooked on to another from outside is as late as that is.
            r#"<Target Name="T" AfterTargets="U" DependsOnTargets="Compile" /><Target Name="U" />"#,
            // As `Microsoft.Testing.Platform.MSBuild` has it, `Test` defined or not.
            r#"<Target Name="T" AfterTargets="Test"><CallTarget Targets="U" /></Target>
               <Target Name="U"><CallTarget Targets="VSTest" /></Target>"#,
            // Replacing what is there to be, or runs late.
            r#"<Target Name="BeforeBuild" DependsOnTargets="U" /><Target Name="U" />"#,
            r#"<Target Name="Compile" DependsOnTargets="CoreCompile" />"#,
            r#"<Target Name="Left" DependsOnTargets="T" /><Target Name="T" />"#,
        ] {
            assert!(kept("", extra, &[]), "{extra}");
        }
        for extra in [
            // An early one runs a target of the SDK's.
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="Compile" />"#,
            r#"<Target Name="T" AfterTargets="prepareforbuild" DependsOnTargets="GetFrameworkPaths" />"#,
            r#"<Target Name="T" AfterTargets="Unknown" DependsOnTargets="Compile" />"#,
            r#"<Target Name="BeforeBuild" DependsOnTargets="U" />
               <Target Name="U"><CallTarget Targets="Compile" /></Target>"#,
            r#"<Target Name="T" AfterTargets="U" DependsOnTargets="Compile" />
               <Target Name="U" AfterTargets="V" /><Target Name="V" BeforeTargets="PrepareForBuild" />"#,
            r#"<Target Name="T" BeforeTargets="U" DependsOnTargets="Compile" /><Target Name="U" />
               <Target Name="BeforeBuild" DependsOnTargets="U" />"#,
            // One that has the SDK's name, or that the SDK's hook on to.
            r#"<Target Name="GetFrameworkPaths" />"#,
            r#"<Target Name="PrepareForBuild" />"#,
            r#"<Target Name="Build" DependsOnTargets="CoreBuild" />"#,
            r#"<Target Name="Compile" BeforeTargets="PrepareForBuild" />"#,
            r#"<Target Name="Store" BeforeTargets="PrepareForBuild" />"#,
            // One that the SDK's run and it leaves undefined.
            r#"<Target Name="Left" DependsOnTargets="Compile" />"#,
            // A list the SDK reads is replaced, or given a target of the SDK's.
            r#"<Target Name="T"><PropertyGroup><PrepareForBuildDependsOn>U
               </PrepareForBuildDependsOn></PropertyGroup></Target><Target Name="U" />"#,
            r#"<Target Name="T"><PropertyGroup><PrepareForBuildDependsOn />
               </PropertyGroup></Target>"#,
            r#"<Target Name="T"><PropertyGroup><GetFrameworkPathsDependsOn>
               Compile;$(GetFrameworkPathsDependsOn)</GetFrameworkPathsDependsOn>
               </PropertyGroup></Target>"#,
            r#"<Target Name="T"><Task><Output TaskParameter="P"
               PropertyName="PrepareForBuildDependsOn" /></Task></Target>"#,
            // `Build` may be skipped.
            r#"<Target Name="T"><PropertyGroup><_InvalidConfigurationWarning>false
               </_InvalidConfigurationWarning></PropertyGroup></Target>"#,
            // What is not read may be any of these.
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><MSBuild Projects="X" /></Target>"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><MSBuild Projects="X" Targets=" ; " /></Target>"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><a.CALLTARGET targets="U" /></Target>
               <Target Name="U" />"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="$(None)" />"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="Compi%6ce" />"#,
            r#"<Target Name="T" BeforeTargets="$(X)" />"#,
            r#"<Target Name="T%2DU" />"#,
        ] {
            assert!(!kept("", extra, &[]), "{extra}");
        }
    }

    #[test]
    fn the_targets_a_document_selects_are_the_sdk_s_or_harmless() {
        let extra = r#"<Target Name="T" /><Target Name="U" DependsOnTargets="Compile" />"#;
        for (root, expected) in [
            (r#"InitialTargets="T""#, true),
            (r#"InitialTargets="T;U""#, false),
            (r#"InitialTargets="Compile""#, false),
            (r#"InitialTargets="$(X)""#, false),
            (r#"DefaultTargets=" build ""#, true),
            (r#"DefaultTargets="T""#, false),
            (r#"DefaultTargets="T;Build""#, false),
            (r#"DefaultTargets="Build;Pack""#, false),
            (r#"DefaultTargets="$(X)""#, false),
        ] {
            assert_eq!(kept(root, extra, &[]), expected, "{root}");
        }
    }

    #[test]
    fn a_list_the_sdk_reads_holds_its_own_targets_and_harmless_ones() {
        let extra = r#"<Target Name="T" /><Target Name="U" DependsOnTargets="Compile" />
            <Target Name="AssignLinkMetadata" DependsOnTargets="Compile" />"#;
        for (name, value, expected) in [
            ("BuildDependsOn", "T;BeforeBuild;CoreBuild;U;Compile", true),
            ("BuildDependsOn", "U;CoreBuild", false),
            ("BuildDependsOn", "Compile;CoreBuild", false),
            ("BuildDependsOn", "BeforeBuild", false),
            ("CoreBuildDependsOn", "T;PrepareForBuild;U", true),
            (
                "CoreBuildDependsOn",
                "GetFrameworkPaths;PrepareForBuild",
                false,
            ),
            ("CoreBuildDependsOn", "Compile", false),
            ("PrepareForBuildDependsOn", "GetFrameworkPaths;T", true),
            ("PrepareForBuildDependsOn", "GetFrameworkPaths;U", false),
            ("PrepareForBuildDependsOn", "Compile", false),
            ("GetFrameworkPathsDependsOn", "T", true),
            ("GetFrameworkPathsDependsOn", "GetFrameworkPaths", false),
            ("GetReferenceAssemblyPathsDependsOn", "U", false),
            ("PostBuildEventDependsOn", "T", true),
            ("PostBuildEventDependsOn", "U", false),
            // One of the SDK's own names, defined here by the project alone.
            ("PrepareForBuildDependsOn", "AssignLinkMetadata", false),
            ("_GenerateSourceLinkFileBeforeTargets", "Compile", true),
            ("_GenerateSourceLinkFileBeforeTargets", "BeforeBuild", false),
            ("_GenerateSourceLinkFileBeforeTargets", "T", false),
            ("_InvalidConfigurationWarning", "false", false),
        ] {
            assert_eq!(
                kept("", extra, &[(name, value)]),
                expected,
                "{name}={value}"
            );
        }
    }
}
