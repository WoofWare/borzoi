//! Whether a project's own targets leave the symbols the SDK adds for the
//! framework as [`super::framework_defines`] works them out.
//!
//! From SDK 9 on, `AddImplicitDefineConstants` adds them after
//! `PrepareForBuild`. A compile that starts before then is handed none of them,
//! and one of the targets it depends on ([`TARGETS`]), run sooner than it asks,
//! may read what another has yet to write. So this finds what may start before
//! it does, by over-approximation. Down the chain `Build`, `CoreBuild`,
//! `PrepareForBuild`, that is what stands before each link in its list, what
//! hooks on to the last, and whatever those bring in: the targets they depend
//! on or call, and the ones that run before or after them. (What runs before
//! `Build` or `CoreBuild` runs after its list does.) If `CoreCompile` is among
//! them, or a list names one of [`TARGETS`], the symbols are not known. A
//! target whose condition is false runs its hooks and none of what it depends
//! on, so neither `Build` nor `CoreBuild` may be skipped ([`Lists::holds`]).
//! No other condition is looked at: a target that would be skipped counts as
//! run, and every definition of a name counts, though MSBuild keeps the last.
//! So does a compile that starts before `PrepareForBuild`, though the SDK's own
//! depends on it and MSBuild refuses the cycle.
//!
//! What a document outside the SDK says is not interpreted. Its lists of targets
//! are read where they are literal ([`literal_list`]), and one that is not
//! declines: any that hooks a target on, and any that the walk reaches. An
//! element that may be a task that runs targets declines unless each of its
//! attributes is one of [`CALL_ATTRIBUTES`]. What it reaches runs only other
//! targets from outside the SDK: one that depends on or calls a target the SDK
//! defines declines, as what that one does then is the SDK's to change, and was
//! not written to come this early. The SDK's own lists may hold
//! properties. One that a target outside the SDK writes may hold what
//! [`ForeignDefinitions`] read there, itself a literal list or nothing.
//!
//! A target of the SDK's with an `MSBuild` task declines where it is reached:
//! the project it builds may be this one. The build is of the target `Build`, as
//! `dotnet build` runs it. A task that runs targets by other means (`Exec` of a
//! `dotnet build`, or a task of a package's that asks the engine) is not seen,
//! nor is what another project does that a target outside the SDK builds, which
//! may build this one again (an accepted gap:
//! [`ParsedProject::define_constants`](crate::ParsedProject::define_constants)).
//!
//! `target_order_diff` holds the answer to the symbols real builds compile with.

use std::collections::{BTreeSet, HashMap, HashSet};

use roxmltree::Node;

use super::framework_defines::TARGETS;
use super::loader::attribute_names;
use super::property_reads::{PropertyRead, PropertyReads};
use crate::ForeignDefinitions;
use crate::document::attribute;

/// The links from `Build` to the target the caller's runs after.
const CHAIN: [&str; 3] = ["build", "corebuild", "prepareforbuild"];

const COMPILE: &str = "corecompile";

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

/// What one `<Target>` says of when it runs, as written.
#[derive(Clone, Debug)]
struct Schedule {
    /// The name, lowercase.
    name: String,
    /// Whether a document outside the SDK defines it.
    outside: bool,
    condition: Option<String>,
    before: Option<String>,
    after: Option<String>,
    depends: Option<String>,
    /// The lists the elements in it run, each `None` where it is not read.
    calls: Vec<Option<String>>,
}

/// The targets the walk met, in order.
#[derive(Clone, Debug, Default)]
pub(super) struct TargetOrder {
    targets: Vec<Schedule>,
    /// Each document's `InitialTargets`, which run before anything.
    initial: Vec<String>,
    /// The properties the SDK's targets write, lowercase.
    sdk_writes: HashSet<String>,
}

/// A list of targets is not one this reads.
struct Unread;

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

fn is_define_target(name: &str) -> bool {
    TARGETS.iter().any(|known| known.eq_ignore_ascii_case(name))
}

impl TargetOrder {
    /// Record a `<Target>` named `name`, which a document `outside` the SDK
    /// defines, or one of the SDK's.
    pub(super) fn record(&mut self, name: &str, node: Node<'_, '_>, outside: bool) {
        let list = |name: &str| attribute(node, name).map(|list| list.into_owned());
        let elements = || node.descendants().skip(1).filter(Node::is_element);
        if !outside {
            self.sdk_writes.extend(elements().filter_map(sdk_write));
        }
        self.targets.push(Schedule {
            name: name.to_ascii_lowercase(),
            outside,
            condition: list("Condition"),
            before: list("BeforeTargets"),
            after: list("AfterTargets"),
            depends: list("DependsOnTargets"),
            calls: match outside {
                true => elements().flat_map(outside_calls).collect(),
                false => elements().filter_map(sdk_call).collect(),
            },
        });
    }

    /// Record a document's `InitialTargets`.
    pub(super) fn record_initial(&mut self, targets: &str) {
        self.initial.push(targets.to_string());
    }

    /// Whether a build may start `CoreCompile`, or one of [`TARGETS`] by another
    /// way than theirs, before `target`, which runs after `PrepareForBuild`.
    /// `written` is what the documents outside the SDK define.
    pub(super) fn may_disturb(
        &self,
        target: &str,
        written: [&ForeignDefinitions; 2],
        reads: &PropertyReads,
    ) -> bool {
        self.disturbs(target, written, reads).unwrap_or(true)
    }

    fn disturbs(
        &self,
        target: &str,
        written: [&ForeignDefinitions; 2],
        reads: &PropertyReads,
    ) -> Result<bool, Unread> {
        let lists = Lists {
            sdk_writes: &self.sdk_writes,
            written,
            reads,
        };
        // What hooks on to each target, and whether it runs before it.
        let mut hooks: HashMap<String, Vec<(&str, bool)>> = HashMap::new();
        for hook in &self.targets {
            // A name that is not literal may be that of a target a literal
            // list names.
            if literal_list(&hook.name).is_none_or(|names| names != [&hook.name[..]]) {
                return Err(Unread);
            }
            for (to, before) in [(&hook.before, true), (&hook.after, false)] {
                for to in lists.any(to.as_deref().unwrap_or_default(), hook.outside)? {
                    hooks.entry(to).or_default().push((&hook.name, before));
                }
            }
        }
        let of_the_sdk: HashSet<&str> = self
            .targets
            .iter()
            .filter(|found| !found.outside)
            .map(|found| &found.name[..])
            .collect();
        let target = target.to_ascii_lowercase();
        // What lists name, and then what hooks bring in.
        let mut named: Vec<String> = Vec::new();
        // What each link's list holds before the next link.
        for (link, next) in CHAIN.iter().zip(&CHAIN[1..]) {
            let link = self
                .targets
                .iter()
                .rev()
                .find(|found| found.name == *link)
                .ok_or(Unread)?;
            if !link.condition.as_deref().is_none_or(|c| lists.holds(c)) {
                return Err(Unread);
            }
            let depends =
                lists.in_order(link.depends.as_deref().unwrap_or_default(), link.outside)?;
            let at = depends.iter().position(|name| name == next).ok_or(Unread)?;
            named.extend(depends.into_iter().take(at));
        }
        // MSBuild reads these as it meets each document, with the values
        // properties have by then.
        for initial in &self.initial {
            named.extend(literal_list(initial).ok_or(Unread)?);
        }

        // The last link starts before `target` does, with all it brings in.
        let mut pending: Vec<String> = vec![CHAIN[CHAIN.len() - 1].to_string()];
        let mut started: BTreeSet<String> = BTreeSet::new();
        loop {
            for name in named.drain(..) {
                if name == COMPILE || is_define_target(&name) {
                    return Ok(true);
                }
                pending.push(name);
            }
            let Some(name) = pending.pop() else {
                return Ok(false);
            };
            if name == COMPILE {
                return Ok(true);
            }
            if !started.insert(name.clone()) {
                continue;
            }
            for definition in self.targets.iter().filter(|found| found.name == name) {
                let depends = lists.any(
                    definition.depends.as_deref().unwrap_or_default(),
                    definition.outside,
                )?;
                let mut calls = Vec::new();
                for call in &definition.calls {
                    let call = call.as_deref().ok_or(Unread)?;
                    calls.extend(lists.any(call, definition.outside)?);
                }
                let mut runs = depends.iter().chain(&calls);
                if definition.outside && runs.any(|name| of_the_sdk.contains(&name[..])) {
                    return Err(Unread);
                }
                match is_define_target(&name) {
                    true => pending.extend(depends),
                    false => named.extend(depends),
                }
                named.extend(calls);
            }
            // What runs after `target` is after it.
            pending.extend(
                hooks
                    .get(&name)
                    .into_iter()
                    .flatten()
                    .filter(|(_, before)| *before || name != target)
                    .map(|(hook, _)| hook.to_string()),
            );
        }
    }
}

/// The lists that `node`, inside a target outside the SDK, may run. MSBuild
/// finds a task by the end of its name, in any case, so any element whose name
/// ends in that of a task that runs targets counts.
fn outside_calls(node: Node<'_, '_>) -> Vec<Option<String>> {
    let name = node.tag_name().name().to_ascii_lowercase();
    if !["calltarget", "msbuild", "onerror"]
        .iter()
        .any(|task| name.ends_with(task))
    {
        return Vec::new();
    }
    let known = |name: &&str| CALL_ATTRIBUTES.contains(name);
    let lists: Vec<_> = ["Targets", "ExecuteTargets"]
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

/// The list that `node`, inside one of the SDK's targets, runs: not read for an
/// `MSBuild` task, which may build any project.
fn sdk_call(node: Node<'_, '_>) -> Option<Option<String>> {
    let list = match node.tag_name().name() {
        "CallTarget" => "Targets",
        "OnError" => "ExecuteTargets",
        "MSBuild" => return Some(None),
        _ => return None,
    };
    Some(attribute(node, list).map(|list| list.into_owned()))
}

/// The property that `node`, inside one of the SDK's targets, writes, lowercase.
fn sdk_write(node: Node<'_, '_>) -> Option<String> {
    let name = node.tag_name().name();
    if name == "Output" {
        return attribute(node, "PropertyName").map(|name| name.to_ascii_lowercase());
    }
    let group = node.parent_element()?.tag_name().name();
    (group == "PropertyGroup").then(|| name.to_ascii_lowercase())
}

/// The reader of lists of targets, as the module's docs state it.
struct Lists<'a> {
    sdk_writes: &'a HashSet<String>,
    written: [&'a ForeignDefinitions; 2],
    reads: &'a PropertyReads,
}

impl Lists<'_> {
    /// Every name `raw` may hold while a build runs. A property that is a whole
    /// entry of it may hold what the evaluation gave it, or what a target
    /// outside the SDK writes.
    fn any(&self, raw: &str, outside: bool) -> Result<Vec<String>, Unread> {
        if outside {
            return literal_list(raw).ok_or(Unread);
        }
        let mut names = Vec::new();
        for entry in raw.split(';').map(str::trim) {
            let property = entry
                .strip_prefix("$(")
                .and_then(|entry| entry.strip_suffix(')'))
                .map(str::to_ascii_lowercase);
            let Some(property) = property else {
                names.extend(self.in_order(entry, outside)?);
                continue;
            };
            names.extend(literal_list(&self.evaluated(&property)?).ok_or(Unread)?);
            for written in self.written {
                if let Some(list) = written.build_time_list(&property) {
                    names.extend(list.ok_or(Unread)?.iter().cloned());
                }
            }
        }
        Ok(names)
    }

    /// The names in `raw`, in order. No target outside the SDK may write a
    /// property in it.
    fn in_order(&self, raw: &str, outside: bool) -> Result<Vec<String>, Unread> {
        if outside {
            return literal_list(raw).ok_or(Unread);
        }
        let mut list = String::new();
        let mut rest = raw;
        while let Some(at) = rest.find("$(") {
            list.push_str(&rest[..at]);
            let end = rest[at..].find(')').ok_or(Unread)? + at;
            let property = rest[at + 2..end].to_ascii_lowercase();
            if self
                .written
                .iter()
                .any(|written| written.build_time_list(&property).is_some())
            {
                return Err(Unread);
            }
            list.push_str(&self.evaluated(&property)?);
            rest = &rest[end + 1..];
        }
        list.push_str(rest);
        literal_list(&list).ok_or(Unread)
    }

    /// Whether `condition`, of one of the SDK's targets, is known to hold when
    /// the target starts: it is the SDK's test that the configuration is not
    /// one to skip, and no target may change what it reads.
    fn holds(&self, condition: &str) -> bool {
        const SKIPS: &str = "_InvalidConfigurationWarning";
        condition.trim() == format!("'$({SKIPS})' != 'true'")
            && !self
                .written
                .iter()
                .any(|written| written.names_property_at_build_time(SKIPS))
            && self
                .evaluated(&SKIPS.to_ascii_lowercase())
                .is_ok_and(|value| !value.eq_ignore_ascii_case("true"))
    }

    /// The value the evaluation gives `property`, lowercase. MSBuild's own turn
    /// on the file they are read in, or on the task before.
    fn evaluated(&self, property: &str) -> Result<String, Unread> {
        if !super::is_valid_name(property)
            || property.starts_with("msbuild")
            || self.sdk_writes.contains(property)
        {
            return Err(Unread);
        }
        match self.reads.read(property) {
            PropertyRead::Unset => Ok(String::new()),
            PropertyRead::Value(value) => Ok(value),
            _ => Err(Unread),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reads_of(values: &[(&str, &str)]) -> PropertyReads {
        PropertyReads {
            named: values
                .iter()
                .map(|(name, value)| {
                    let read = PropertyRead::Value(value.to_string());
                    (name.to_ascii_lowercase(), read)
                })
                .collect(),
            ..PropertyReads::default()
        }
    }

    /// Whether a build of the SDK's chain with `extra` targets, every one outside
    /// the SDK, may disturb the target.
    fn may_disturb(extra: &str, properties: &[(&str, &str)]) -> bool {
        may_disturb_after(extra, properties, "")
    }

    /// [`may_disturb`], where a document names `initial` as its `InitialTargets`.
    fn may_disturb_after(extra: &str, properties: &[(&str, &str)], initial: &str) -> bool {
        const SDK: &str = r#"
            <Target Name="Build" Condition=" '$(_InvalidConfigurationWarning)' != 'true' "
                    DependsOnTargets="$(BuildDependsOn)" />
            <Target Name="CoreBuild" DependsOnTargets="$(CoreBuildDependsOn)" />
            <Target Name="PrepareForBuild" DependsOnTargets="$(PrepareForBuildDependsOn)" />
            <Target Name="Compile" DependsOnTargets="CoreCompile" />
            <Target Name="CoreCompile" />
            <Target Name="Pack" AfterTargets="Build" DependsOnTargets="Compile" />
            <Target Name="Added" AfterTargets="PrepareForBuild" DependsOnTargets="Helper" />
            <Target Name="Helper" />
            <Target Name="Again"><MSBuild Projects="@(X)" Targets="Helper" /></Target>"#;
        let mut order = TargetOrder::default();
        let mut foreign = ForeignDefinitions::default();
        for (source, outside) in [(SDK, false), (extra, true)] {
            let source = format!("<Project>{source}</Project>");
            let document = crate::document::parse(&source).unwrap();
            if outside {
                foreign.record_document(document.root_element(), std::path::Path::new("p"));
            }
            for node in document.root_element().children().filter(Node::is_element) {
                if let Some(name) = attribute(node, "Name") {
                    order.record(&name, node, outside);
                }
            }
        }
        let mut all = vec![
            ("BuildDependsOn", "BeforeBuild; CoreBuild; AfterBuild"),
            ("CoreBuildDependsOn", "Options;PrepareForBuild;Compile"),
        ];
        all.extend(properties);
        order.record_initial(initial);
        order.may_disturb(
            "Added",
            [&foreign, &ForeignDefinitions::default()],
            &reads_of(&all),
        )
    }

    #[test]
    fn the_target_is_disturbed_only_where_something_before_it_may() {
        for extra in [
            "",
            // After the chain, or in it after the target.
            r#"<Target Name="T" AfterTargets="Build" DependsOnTargets="Compile" />"#,
            r#"<Target Name="T" BeforeTargets="Compile" DependsOnTargets="CoreCompile" />"#,
            r#"<Target Name="T" AfterTargets="Added" DependsOnTargets="Compile" />"#,
            r#"<Target Name="T" AfterTargets="CoreCompile"><CallTarget Targets="Compile" /></Target>"#,
            // What it calls, or adds to a list, does not reach it.
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><CallTarget Targets="U" /></Target>
               <Target Name="U" />"#,
            // A hook before a link runs after the link's list.
            r#"<Target Name="T" BeforeTargets="Build;CoreBuild" DependsOnTargets="Compile" />"#,
            r#"<Target Name="T"><PropertyGroup><PrepareForBuildDependsOn>
               U;$(PrepareForBuildDependsOn)</PrepareForBuildDependsOn></PropertyGroup></Target>
               <Target Name="U"><MSBuild Projects="@(X)" Targets="V" /></Target>"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="U" />
               <Target Name="U" DependsOnTargets="T;Absent" />"#,
        ] {
            assert!(!may_disturb(extra, &[]), "{extra}");
        }
        for extra in [
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="Compile" />"#,
            r#"<Target Name="T" AfterTargets="prepareforbuild" DependsOnTargets="Compile" />"#,
            r#"<Target Name="T" BeforeTargets="BeforeBuild" DependsOnTargets="CoreCompile" />"#,
            r#"<Target Name="BeforeBuild" DependsOnTargets="U" />
               <Target Name="U" /><Target Name="T" AfterTargets="U" DependsOnTargets="Compile" />"#,
            r#"<Target Name="T" BeforeTargets="Helper" DependsOnTargets="Compile" />"#,
            r#"<Target Name="T" BeforeTargets="Added" DependsOnTargets="Compile" />"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><CallTarget Targets="U" /></Target>
               <Target Name="U" DependsOnTargets="Compile" />"#,
            r#"<Target Name="T"><PropertyGroup><PrepareForBuildDependsOn>U
               </PrepareForBuildDependsOn></PropertyGroup></Target>
               <Target Name="U" DependsOnTargets="$(More)" />
               <Target Name="W"><PropertyGroup><More>$(More);Compile</More></PropertyGroup></Target>"#,
            r#"<Target Name="T"><Task><Output TaskParameter="P"
               PropertyName="PrepareForBuildDependsOn" /></Task></Target>"#,
            // A target of the SDK's, from outside it.
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="U" />
               <Target Name="U" DependsOnTargets="Helper" />"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><CallTarget Targets="Helper" /></Target>"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="Helper" />
               <Target Name="Helper" />"#,
            // A project's default targets.
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><MSBuild Projects="X" Targets=" ; " /></Target>"#,
            // `Build` may be skipped.
            r#"<Target Name="T"><PropertyGroup><_InvalidConfigurationWarning>true
               </_InvalidConfigurationWarning></PropertyGroup></Target>"#,
            // What is not read may be any of these.
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><MSBuild Projects="X" /></Target>"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><CallTarget Targets="@(X)" /></Target>"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="@(X)" />"#,
            r#"<Target Name="T" BeforeTargets="$([System.String]::Copy('X'))" />"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="Compi%6ce" />"#,
            r#"<Target Name="T"><PropertyGroup><CoreBuildDependsOn>X</CoreBuildDependsOn>
               </PropertyGroup></Target>"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="$(None)" />"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><a.CALLTARGET targets="U" /></Target>"#,
            r#"<Target Name="T"><PropertyGroup><PrepareForBuildDependsOn>U<!-- --></PrepareForBuildDependsOn>
               </PropertyGroup></Target>"#,
            // A target the caller's depends on, by a list of another's.
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"
               DependsOnTargets="generateNETCompatibleDefineConstants" />"#,
        ] {
            assert!(may_disturb(extra, &[]), "{extra}");
        }
    }

    #[test]
    fn a_document_s_initial_targets_come_first() {
        let extra = r#"<Target Name="T" /><Target Name="U" DependsOnTargets="Compile" />"#;
        for (initial, expected) in [("T", false), ("T;U", true), ("$(X)", true)] {
            assert_eq!(
                may_disturb_after(extra, &[], initial),
                expected,
                "{initial}"
            );
        }
    }

    #[test]
    fn the_chain_is_the_one_the_properties_spell() {
        for (name, value, expected) in [
            ("PrepareForBuildDependsOn", "Helper", false),
            ("PrepareForBuildDependsOn", "Helper;Compile", true),
            (
                "PrepareForBuildDependsOn",
                "GenerateNETCompatibleDefineConstants",
                true,
            ),
            ("BuildDependsOn", "CoreBuild;Compile", false),
            ("BuildDependsOn", "Compile;CoreBuild", true),
            ("BuildDependsOn", "BeforeBuild", true),
            ("CoreBuildDependsOn", "Compile", true),
            // One whose `MSBuild` task may build this project.
            ("PrepareForBuildDependsOn", "Again", true),
            ("CoreBuildDependsOn", "PrepareForBuild;Again", false),
            ("_InvalidConfigurationWarning", "false", false),
            ("_InvalidConfigurationWarning", "True", true),
        ] {
            assert_eq!(
                may_disturb("", &[(name, value)]),
                expected,
                "{name}={value}"
            );
        }
    }
}
