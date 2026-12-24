//! Whether a build may compile before a target that runs after
//! `PrepareForBuild`.
//!
//! `AddImplicitDefineConstants` adds the framework's symbols after
//! `PrepareForBuild` ([`super::framework_defines`]), so a compile that starts
//! before then is handed none of them. MSBuild's order is found here by
//! over-approximation. Down the chain `Build`, `CoreBuild`, `PrepareForBuild`,
//! what may start before the last has finished is what stands before each link
//! in its list, what hooks on to the last, and whatever those bring in: the
//! targets they depend on or call, and the ones that run before or after them.
//! (What runs before `Build` or `CoreBuild` runs after its list does.) If
//! `CoreCompile` is among them, or something that cannot be read, a compile may
//! come first. Conditions are not looked at, so a target that would be skipped
//! counts as run, and every definition of a name counts, though MSBuild keeps
//! the last. So does a compile that starts before `PrepareForBuild`, though the
//! SDK's own depends on it and MSBuild refuses the cycle.
//!
//! A list of targets is read only where it is made of plain names
//! ([`is_plain`]) and of `$(Property)`s that stand for them: a property that is
//! not one of MSBuild's own, whose value may turn on the file or on the task
//! before, and that the walk vouches for. A property that a target writes, the
//! SDK's targets included, counts as holding every value it may. Any other
//! spelling is not read, nor is any list at all where a target's name is not
//! plain.
//!
//! The `MSBuild` tasks of the SDK's own targets are taken to build other
//! projects. The build is of the target `Build`, as `dotnet build` runs it. A
//! task that runs targets by other means (`Exec` of a `dotnet build`, or a task
//! of a package's that asks the engine) is not seen.
//!
//! `target_order_diff` holds the answer to the order MSBuild runs targets in.

use std::collections::{BTreeSet, HashMap, HashSet};

use roxmltree::Node;

use super::property_reads::{PropertyRead, PropertyReads};
use crate::ForeignDefinitions;
use crate::document::attribute;

/// The links from `Build` to the target the caller's runs after.
const CHAIN: [&str; 3] = ["build", "corebuild", "prepareforbuild"];

const COMPILE: &str = "corecompile";

/// What one `<Target>` says of when it runs, as written.
#[derive(Clone, Debug)]
struct Schedule {
    /// The name, lowercase.
    name: String,
    before: Option<String>,
    after: Option<String>,
    depends: Option<String>,
    calls: Vec<Call>,
    /// The properties it writes, lowercase, each with the text written, or
    /// `None` where a task gives it or the text cannot be read.
    writes: Vec<(String, Option<String>)>,
}

/// An element of a target that runs others.
#[derive(Clone, Debug)]
struct Call {
    /// The list it names, or `None` where that is not one this reads: an
    /// `MSBuild` task that names none builds a project's default targets.
    targets: Option<String>,
    /// Whether it is an `MSBuild` task, which names the projects too.
    of_projects: bool,
}

/// The targets the walk met, in order.
#[derive(Clone, Debug, Default)]
pub(super) struct TargetOrder {
    targets: Vec<Schedule>,
    /// Each document's `InitialTargets`, which run before anything.
    initial: Vec<String>,
}

/// A list of targets is not one this reads.
struct Unread;

/// Whether `name` is a target's name that reads as itself wherever it is
/// written, and that no other spelling but its case stands for.
fn is_plain(name: &str) -> bool {
    name.bytes()
        .all(|byte| byte == b' ' || (byte.is_ascii_graphic() && !b"%$@;*".contains(&byte)))
}

/// The names in `list`, lowercase and in order.
fn split(list: &str) -> Result<Vec<String>, Unread> {
    list.split(';')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| {
            is_plain(name)
                .then(|| name.to_ascii_lowercase())
                .ok_or(Unread)
        })
        .collect()
}

impl TargetOrder {
    pub(super) fn record(&mut self, name: &str, node: Node<'_, '_>) {
        let list = |name: &str| attribute(node, name).map(|list| list.into_owned());
        let elements = || node.descendants().filter(Node::is_element);
        self.targets.push(Schedule {
            name: name.trim().to_ascii_lowercase(),
            before: list("BeforeTargets"),
            after: list("AfterTargets"),
            depends: list("DependsOnTargets"),
            calls: elements().filter_map(call).collect(),
            writes: elements().filter_map(written).collect(),
        });
    }

    /// Record a document's `InitialTargets`.
    pub(super) fn record_initial(&mut self, targets: &str) {
        self.initial.push(targets.to_string());
    }

    /// Whether a build may start `CoreCompile` before `target`, which runs after
    /// `PrepareForBuild`. `outside` is what the documents outside the SDK
    /// define.
    pub(super) fn may_compile_before(
        &self,
        target: &str,
        outside: [&ForeignDefinitions; 2],
        reads: &PropertyReads,
    ) -> bool {
        self.compiles_before(target, outside, reads).unwrap_or(true)
    }

    fn compiles_before(
        &self,
        target: &str,
        outside: [&ForeignDefinitions; 2],
        reads: &PropertyReads,
    ) -> Result<bool, Unread> {
        if !self.targets.iter().all(|target| is_plain(&target.name)) {
            return Err(Unread);
        }
        let mut writes: Writes<'_> = HashMap::new();
        for (property, text) in self.targets.iter().flat_map(|target| &target.writes) {
            writes.entry(property).or_default().push(text.as_deref());
        }
        let evaluated = Lists {
            reads,
            writes: HashMap::new(),
        };
        let lists = Lists { reads, writes };
        // What hooks on to each target, and whether it runs before it. MSBuild
        // reads these before a target runs.
        let mut hooks: HashMap<String, Vec<(&str, bool)>> = HashMap::new();
        for hook in &self.targets {
            for (to, before) in [(&hook.before, true), (&hook.after, false)] {
                for to in evaluated.names(to.as_deref().unwrap_or_default())? {
                    hooks.entry(to).or_default().push((&hook.name, before));
                }
            }
        }
        let target = target.to_ascii_lowercase();
        // The last link starts before `target` does, with all it brings in.
        let mut pending: Vec<String> = vec![CHAIN[CHAIN.len() - 1].to_string()];
        // What each link's list holds before the next link.
        for (link, next) in CHAIN.iter().zip(&CHAIN[1..]) {
            let link = self
                .targets
                .iter()
                .rev()
                .find(|found| found.name == *link)
                .ok_or(Unread)?;
            let depends = lists.names(link.depends.as_deref().unwrap_or_default())?;
            let at = depends.iter().position(|name| name == next).ok_or(Unread)?;
            pending.extend(depends.into_iter().take(at));
        }
        // MSBuild reads these as it meets each document, with the values
        // properties have by then.
        for initial in &self.initial {
            pending.extend(split(initial)?);
        }

        let foreign = |name: &str| outside.iter().any(|of| of.defines_target(name));
        let mut started: BTreeSet<String> = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if name == COMPILE {
                return Ok(true);
            }
            if !started.insert(name.clone()) {
                continue;
            }
            for definition in self.targets.iter().filter(|found| found.name == name) {
                for call in &definition.calls {
                    if call.of_projects && !foreign(&name) {
                        continue;
                    }
                    pending.extend(lists.may_name(call.targets.as_deref().ok_or(Unread)?)?);
                }
                let depends = definition.depends.as_deref().unwrap_or_default();
                pending.extend(lists.may_name(depends)?);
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
        Ok(false)
    }
}

/// What an element inside a target runs: `CallTarget` and `MSBuild`, under any
/// namespace, as MSBuild finds a task by the end of its name, and `OnError`.
fn call(node: Node<'_, '_>) -> Option<Call> {
    let element = node.tag_name().name();
    let task = element
        .rsplit(['.', '+'])
        .next()
        .expect("a split has a first part");
    let list = |name: &str| attribute(node, name).map(|list| list.into_owned());
    if element.eq_ignore_ascii_case("OnError") {
        Some(Call {
            targets: list("ExecuteTargets"),
            of_projects: false,
        })
    } else if task.eq_ignore_ascii_case("CallTarget") {
        Some(Call {
            targets: list("Targets"),
            of_projects: false,
        })
    } else if task.eq_ignore_ascii_case("MSBuild") {
        // A separator of its own may split a name.
        let separated = list("TargetAndPropertyListSeparators").is_some();
        Some(Call {
            targets: list("Targets").filter(|_| !separated),
            of_projects: true,
        })
    } else {
        None
    }
}

/// The property an element inside a target writes, as [`Schedule::writes`]
/// holds it.
fn written(node: Node<'_, '_>) -> Option<(String, Option<String>)> {
    let tag = node.tag_name().name();
    if tag.eq_ignore_ascii_case("Output") {
        return attribute(node, "PropertyName").map(|name| (name.to_ascii_lowercase(), None));
    }
    let group = node.parent_element()?.tag_name().name();
    group.eq_ignore_ascii_case("PropertyGroup").then(|| {
        let text = node
            .children()
            .map(|child| match child.is_comment() {
                true => Some("".into()),
                false => crate::document::text(child),
            })
            .collect::<Option<Vec<_>>>()
            .map(|texts| texts.concat());
        (tag.to_ascii_lowercase(), text)
    })
}

/// The texts targets write to each property.
type Writes<'a> = HashMap<&'a str, Vec<Option<&'a str>>>;

/// The reader of lists of targets, as the module's docs state it.
struct Lists<'a> {
    reads: &'a PropertyReads,
    writes: Writes<'a>,
}

impl Lists<'_> {
    /// The names in `raw`, in order. No property in it may be one a target
    /// writes.
    fn names(&self, raw: &str) -> Result<Vec<String>, Unread> {
        let mut list = String::new();
        let mut rest = raw;
        while let Some(at) = rest.find("$(") {
            list.push_str(&rest[..at]);
            let end = rest[at..].find(')').ok_or(Unread)? + at;
            let property = rest[at + 2..end].to_ascii_lowercase();
            if self.writes.contains_key(property.as_str()) {
                return Err(Unread);
            }
            list.push_str(&self.evaluated(&property)?);
            rest = &rest[end + 1..];
        }
        list.push_str(rest);
        split(&list)
    }

    /// Every name `raw` may hold while a build runs. A property that is a whole
    /// entry of it may hold what the evaluation gave it, or what any target
    /// writes.
    fn may_name(&self, raw: &str) -> Result<Vec<String>, Unread> {
        let mut names = Vec::new();
        let mut seen = HashSet::new();
        let mut pending = vec![raw.to_string()];
        while let Some(raw) = pending.pop() {
            for entry in raw.split(';').map(str::trim) {
                let written = entry
                    .strip_prefix("$(")
                    .and_then(|entry| entry.strip_suffix(')'))
                    .and_then(|name| self.writes.get_key_value(&*name.to_ascii_lowercase()));
                let Some((property, writes)) = written else {
                    names.extend(self.names(entry)?);
                    continue;
                };
                if !seen.insert(*property) {
                    continue;
                }
                pending.push(self.evaluated(property)?);
                for text in writes {
                    pending.push(text.ok_or(Unread)?.to_string());
                }
            }
        }
        Ok(names)
    }

    /// The value the evaluation gives `property`, lowercase.
    fn evaluated(&self, property: &str) -> Result<String, Unread> {
        if !super::is_valid_name(property) || property.starts_with("msbuild") {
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
    /// the SDK, may compile first.
    fn may_compile(extra: &str, properties: &[(&str, &str)]) -> bool {
        may_compile_after(extra, properties, "")
    }

    /// [`may_compile`], where a document names `initial` as its `InitialTargets`.
    fn may_compile_after(extra: &str, properties: &[(&str, &str)], initial: &str) -> bool {
        const SDK: &str = r#"
            <Target Name="Build" DependsOnTargets="$(BuildDependsOn)" />
            <Target Name="CoreBuild" DependsOnTargets="$(CoreBuildDependsOn)" />
            <Target Name="PrepareForBuild" DependsOnTargets="$(PrepareForBuildDependsOn)" />
            <Target Name="Compile" DependsOnTargets="CoreCompile" />
            <Target Name="CoreCompile" />
            <Target Name="Pack" AfterTargets="Build" DependsOnTargets="Compile" />
            <Target Name="Added" AfterTargets="PrepareForBuild" DependsOnTargets="Helper" />
            <Target Name="Helper" />"#;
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
                    order.record(&name, node);
                }
            }
        }
        let mut all = vec![
            ("BuildDependsOn", "BeforeBuild; CoreBuild; AfterBuild"),
            ("CoreBuildDependsOn", "Options;PrepareForBuild;Compile"),
        ];
        all.extend(properties);
        order.record_initial(initial);
        order.may_compile_before(
            "Added",
            [&foreign, &ForeignDefinitions::default()],
            &reads_of(&all),
        )
    }

    #[test]
    fn a_compile_comes_first_only_where_something_before_the_target_reaches_it() {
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
               <Target Name="U" DependsOnTargets="T;Helper" />"#,
        ] {
            assert!(!may_compile(extra, &[]), "{extra}");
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
            // What is not read may be any of these.
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><MSBuild Projects="X" /></Target>"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild"><CallTarget Targets="@(X)" /></Target>"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="@(X)" />"#,
            r#"<Target Name="T" BeforeTargets="$([System.String]::Copy('X'))" />"#,
            r#"<Target Name="T" BeforeTargets="PrepareForBuild" DependsOnTargets="Compi%6ce" />"#,
            r#"<Target Name="T"><PropertyGroup><CoreBuildDependsOn>X</CoreBuildDependsOn>
               </PropertyGroup></Target>"#,
        ] {
            assert!(may_compile(extra, &[]), "{extra}");
        }
    }

    #[test]
    fn a_document_s_initial_targets_come_first() {
        let extra = r#"<Target Name="T" /><Target Name="U" DependsOnTargets="Compile" />"#;
        for (initial, expected) in [("T", false), ("T;U", true), ("$(X)", true)] {
            assert_eq!(
                may_compile_after(extra, &[], initial),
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
            ("BuildDependsOn", "CoreBuild;Compile", false),
            ("BuildDependsOn", "Compile;CoreBuild", true),
            ("BuildDependsOn", "BeforeBuild", true),
            ("CoreBuildDependsOn", "Compile", true),
        ] {
            assert_eq!(
                may_compile("", &[(name, value)]),
                expected,
                "{name}={value}"
            );
        }
    }
}
