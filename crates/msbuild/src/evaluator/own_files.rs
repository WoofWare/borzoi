//! What the project's own files may do to the order of its build, for the symbols
//! the SDK adds to be known ([`super::framework_defines`], [`super::outer_build`]).
//!
//! [`super::target_order`] judges every document outside the SDK, and declines
//! what it finds may start one of the SDK's targets too soon. The files of the
//! project's own are held to more: to a closed list of what they may do at all, so
//! that an arrangement no one has thought of declines rather than passes. They may
//!
//! - take the SDK in once, its `Sdk.props` and then its `Sdk.targets`, and no other
//!   file of it;
//! - not name `InitialTargets`, nor write a property by which the SDK says which
//!   targets run, or when ([`order_properties`]), by whatever name the build may
//!   work out;
//! - replace none of the SDK's targets but those known to start late that do not lead
//!   to the ones that add the symbols, and `BeforeBuild`, which is there to be;
//! - have a target start early, as [`super::target_order`] reckons that, only if all
//!   it holds is one of [`GROUPS`] and [`TASKS`], the tasks MSBuild's own, and all it
//!   depends on is defined outside the SDK.
//!
//! A package's files are what packages that many projects use need them to be, which
//! is more than this list, and are held to [`super::target_order`] alone. A file is a
//! package's where it lies in one of the folders NuGet's restore names
//! (`$(NuGetPackageFolders)`), unless the project does too. Any other file outside
//! the SDK is the project's own, workload manifests aside.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::lexically_normal;
use super::outer_build::INNER_TARGETS;
use super::property_reads::{PropertyRead, PropertyReads};
use super::target_order::{CHAIN, HOOK_LISTS, LATE, LISTS, REPLACEABLE, SKIPS_BUILD, TargetOrder};
use crate::{Arrangement, ForeignDefinitions, ProjectArrangement};

/// The properties by which the SDK says which of its targets run, and when.
fn order_properties() -> impl Iterator<Item = &'static str> {
    let lists = LISTS.iter().map(|list| list.property);
    lists.chain(HOOK_LISTS).chain([INNER_TARGETS, SKIPS_BUILD])
}

/// The groups that a target of the project's which starts early may hold, and the
/// tasks: none runs a target or writes a file.
const GROUPS: [&str; 2] = ["PropertyGroup", "ItemGroup"];
const TASKS: [&str; 3] = ["Message", "Warning", "Error"];

/// The files an evaluation read from outside the SDK, and what they took of it.
#[derive(Clone, Debug)]
pub(super) struct OutsideFiles {
    /// Those that no workload brought.
    documents: BTreeSet<PathBuf>,
    /// Each file of the SDK's that one of them imports, in the order of the walk.
    sdk_imports: Vec<(PathBuf, PathBuf)>,
}

impl OutsideFiles {
    /// Those of an evaluation of the project at `entry`.
    pub(super) fn of(entry: &Path) -> Self {
        Self {
            documents: BTreeSet::from([entry.to_path_buf()]),
            sdk_imports: Vec::new(),
        }
    }

    pub(super) fn record(&mut self, file: &Path) {
        self.documents.insert(file.to_path_buf());
    }

    /// Record that `importer` imports `file`, one of the SDK's.
    pub(super) fn record_sdk_import(&mut self, importer: &Path, file: &Path) {
        let import = (importer.to_path_buf(), file.to_path_buf());
        self.sdk_imports.push(import);
    }

    /// The files of the project's own, `entry` among them.
    pub(super) fn own(&self, entry: &Path, reads: &PropertyReads) -> OwnFiles<'_> {
        let folders = match reads.read("NuGetPackageFolders") {
            PropertyRead::Value(folders) => folders,
            _ => String::new(),
        };
        let entry = lexically_normal(entry);
        let folders: Vec<PathBuf> = folders
            .split(';')
            .map(|folder| lexically_normal(Path::new(folder.trim())))
            .filter(|folder| folder.has_root() && !entry.starts_with(folder))
            .collect();
        let is_own = |file: &&PathBuf| {
            let file = lexically_normal(file);
            !folders.iter().any(|folder| file.starts_with(folder))
        };
        OwnFiles {
            documents: self.documents.iter().filter(is_own).collect(),
            sdk_imports: &self.sdk_imports,
        }
    }
}

/// The project's own files.
pub(super) struct OwnFiles<'a> {
    documents: BTreeSet<&'a PathBuf>,
    sdk_imports: &'a [(PathBuf, PathBuf)],
}

impl OwnFiles<'_> {
    /// What one of them does that is not on the list, whatever starts early.
    pub(super) fn arrangement(
        &self,
        order: &TargetOrder,
        foreign: &ForeignDefinitions,
    ) -> Option<ProjectArrangement> {
        let found = |file: &PathBuf, what| {
            let file = file.clone();
            Some(ProjectArrangement { file, what })
        };
        let is_own = |file: &&PathBuf| self.documents.contains(file);

        let imports = self.sdk_imports.iter();
        let imports: Vec<_> = imports.filter(|(importer, _)| is_own(&importer)).collect();
        if let Some((importer, _)) = imports.first()
            && !is_the_sdk_once(imports.iter().map(|(_, file)| file.as_path()))
        {
            return found(importer, Arrangement::ImportsOfSdk);
        }
        let initial = foreign.target_selections.get("initialtargets");
        if let Some(file) = initial.into_iter().flatten().find(is_own) {
            return found(file, Arrangement::InitialTargets);
        }
        for name in order_properties() {
            if let Some(file) = foreign.property_files(name).find(is_own) {
                let name = name.to_string();
                return found(file, Arrangement::OrderProperty { name });
            }
        }
        for target in order
            .outside_targets()
            .filter(|target| is_own(&&target.file))
        {
            let among = |names: &[&str]| names.iter().any(|n| n.eq_ignore_ascii_case(&target.name));
            let may = among(&LATE) || among(&[REPLACEABLE]);
            let leads = among(&CHAIN.map(|(link, _)| link));
            if order.is_the_sdk_s_target(&target.name) && (leads || !may) {
                let name = target.written.clone();
                return found(&target.file, Arrangement::ReplacesTarget { name });
            }
        }
        None
    }

    /// A target of theirs that is not on the list, of the ones in `started`, which
    /// are the names of those that may start early.
    pub(super) fn early_target(
        &self,
        order: &TargetOrder,
        definitions: [&ForeignDefinitions; 2],
        started: &BTreeSet<String>,
    ) -> Option<ProjectArrangement> {
        let starts = |name: &str| started.contains(name) || name.eq_ignore_ascii_case(REPLACEABLE);
        let is_inert = |element: &String| {
            let element = &element[..];
            let replaced = || definitions.iter().any(|of| of.defines_task(element));
            GROUPS.contains(&element) || (TASKS.contains(&element) && !replaced())
        };
        let mut targets = order.outside_targets();
        let target = targets.find(|target| {
            self.documents.contains(&target.file)
                && starts(&target.name)
                && !(target.elements.iter().all(is_inert) && order.depends_on_outsiders(target))
        })?;
        Some(ProjectArrangement {
            file: target.file.clone(),
            what: Arrangement::EarlyTarget {
                name: target.written.clone(),
            },
        })
    }
}

/// Whether `files` are the SDK's `Sdk.props` and its `Sdk.targets`, in that order.
fn is_the_sdk_once<'a>(files: impl Iterator<Item = &'a Path>) -> bool {
    let files: Vec<_> = files
        .map(|file| {
            (
                file.parent(),
                file.file_name().and_then(|name| name.to_str()),
            )
        })
        .collect();
    let [
        (props_dir, Some("Sdk.props")),
        (targets_dir, Some("Sdk.targets")),
    ] = files[..]
    else {
        return false;
    };
    props_dir == targets_dir
}

#[cfg(test)]
mod tests {
    use roxmltree::Node;

    use super::*;
    use crate::document::{attribute, parse};

    const ENTRY: &str = "/r/p/P.fsproj";

    /// What is found in `files` outside the SDK, where every target of theirs starts
    /// early and `imports` are the files of the SDK's that the project takes in.
    fn found(files: &[(&str, &str)], imports: &[&str]) -> Option<ProjectArrangement> {
        let mut order = TargetOrder::default();
        let mut foreign = ForeignDefinitions::default();
        let mut outside = OutsideFiles::of(Path::new(ENTRY));
        for file in imports {
            outside.record_sdk_import(Path::new(ENTRY), Path::new(file));
        }
        let sdk = r#"<Project><Target Name="Build" /><Target Name="BeforeBuild" />
            <Target Name="GetFrameworkPaths" /><Target Name="Compile" /></Project>"#;
        let mut started = BTreeSet::new();
        for (file, source) in [(None, sdk)].into_iter().chain(
            files
                .iter()
                .map(|(file, source)| (Some(Path::new(file)), *source)),
        ) {
            let document = parse(source).unwrap();
            let root = document.root_element();
            if let Some(file) = file {
                foreign.record_document(root, file);
                outside.record(file);
            }
            order.record_document(root, file.is_some());
            for node in root.children().filter(Node::is_element) {
                let Some(name) = attribute(node, "Name") else {
                    continue;
                };
                order.record(&name, node, file);
                if file.is_some() {
                    started.insert(name.to_ascii_lowercase());
                }
            }
        }
        let folders = PropertyRead::Value("/r/packages/;/r;/elsewhere".to_string());
        let reads = PropertyReads {
            named: [("nugetpackagefolders".to_string(), folders)].into(),
            ..PropertyReads::default()
        };
        let own = outside.own(Path::new(ENTRY), &reads);
        let definitions = [&foreign, &ForeignDefinitions::default()];
        own.arrangement(&order, &foreign)
            .or_else(|| own.early_target(&order, definitions, &started))
    }

    /// Each of these gave a wrong answer once, by a way round a rule that looked for
    /// it. Here each is found with no such rule.
    #[test]
    fn what_once_gave_a_wrong_answer_is_not_on_the_list() {
        let property = |name: &str| Arrangement::OrderProperty { name: name.into() };
        let early = |name: &str| Arrangement::EarlyTarget { name: name.into() };
        let sdk = "/d/sdk/10.0.401/Sdks/Microsoft.NET.Sdk/Sdk";
        let (props, targets) = (format!("{sdk}/Sdk.props"), format!("{sdk}/Sdk.targets"));
        let usual = [&props[..], &targets[..]];
        let common = "/d/sdk/10.0.401/Microsoft.Common.targets";
        for (inside, imports, what) in [
            // A target of a name that the SDK runs and leaves to a project.
            (
                r#"<Target Name="ResolveRazorGenerateInputs" DependsOnTargets="Compile" />"#,
                &usual[..],
                early("ResolveRazorGenerateInputs"),
            ),
            // The list of what follows a failure.
            (
                "<PropertyGroup><PostBuildEventDependsOn>T</PostBuildEventDependsOn></PropertyGroup>",
                &usual,
                property("PostBuildEventDependsOn"),
            ),
            // The compiler, run by the project.
            (r#"<Target Name="T"><Fsc /></Target>"#, &usual, early("T")),
            // What an inner build runs.
            (
                "<PropertyGroup><InnerTargets>T;Build</InnerTargets></PropertyGroup>",
                &usual,
                property("InnerTargets"),
            ),
            // The frameworks built by a target of the project's.
            (
                r#"<Target Name="T"><MSBuild Projects="P.fsproj" Targets="T;Build" /></Target>"#,
                &usual[..1],
                Arrangement::ImportsOfSdk,
            ),
            (
                r#"<Target Name="T"><MSBuild Projects="P.fsproj" Targets="T;Build" /></Target>"#,
                &[],
                early("T"),
            ),
            // `Build`, replaced.
            (
                r#"<Target Name="Build" DependsOnTargets="Compile" />"#,
                &usual,
                Arrangement::ReplacesTarget {
                    name: "Build".into(),
                },
            ),
            // The define list, written by a task.
            (
                r#"<Target Name="T"><CreateProperty Value="A">
                   <Output TaskParameter="Value" PropertyName="P" /></CreateProperty></Target>"#,
                &usual,
                early("T"),
            ),
            // A file of the SDK's, read twice.
            ("", &[&props, common, &targets], Arrangement::ImportsOfSdk),
            ("", &[&props, &targets, &targets], Arrangement::ImportsOfSdk),
        ] {
            let source = format!("<Project>{inside}</Project>");
            let file = PathBuf::from("/r/Directory.Build.targets");
            let in_imports = what == Arrangement::ImportsOfSdk;
            let expected = ProjectArrangement {
                file: if in_imports { ENTRY.into() } else { file },
                what,
            };
            let files = [("/r/Directory.Build.targets", &source[..])];
            assert_eq!(found(&files, imports), Some(expected), "{source}");
        }
    }

    #[test]
    fn the_list_is_closed() {
        for (source, listed) in [
            ("<Project />", true),
            (
                r#"<Project DefaultTargets="Build" InitialTargets=" " />"#,
                true,
            ),
            (r#"<Project InitialTargets="T" />"#, false),
            // Messages, properties and items; and other targets from outside the SDK.
            (
                r#"<Project><Target Name="BeforeBuild" DependsOnTargets="T;U" />
                   <Target Name="T"><PropertyGroup><P>1</P></PropertyGroup><ItemGroup><I Include="a" />
                   </ItemGroup><Message Text="x" /><Warning Text="x" /><Error Text="x" /></Target>
                   <Target Name="U" /></Project>"#,
                true,
            ),
            (r#"<Project><Target Name="Compile" /></Project>"#, true),
            (
                r#"<Project><Target Name="GetFrameworkPaths" /></Project>"#,
                false,
            ),
            (
                r#"<Project><Target Name="T" DependsOnTargets="Absent" /></Project>"#,
                false,
            ),
            (
                r#"<Project><Target Name="T" DependsOnTargets="Compile" /></Project>"#,
                false,
            ),
            (
                r#"<Project><Target Name="T" DependsOnTargets="$(P)" /></Project>"#,
                false,
            ),
            (
                r#"<Project><Target Name="BeforeBuild"><Exec Command="x" /></Target></Project>"#,
                false,
            ),
            (
                r#"<Project><Target Name="T"><message Text="x" /></Target></Project>"#,
                false,
            ),
            (
                r#"<Project><Target Name="T"><OnError ExecuteTargets="T" /></Target></Project>"#,
                false,
            ),
            // A task of the project's own by the name of one of MSBuild's.
            (
                r#"<Project><UsingTask TaskName="Mine.Message" AssemblyFile="x" />
                   <Target Name="T"><Message Text="x" /></Target></Project>"#,
                false,
            ),
        ] {
            // Of another package folder, one that is not, and one the project is in.
            for (file, own) in [
                ("/r/Directory.Build.props", true),
                ("/r/p/obj/P.fsproj.nuget.g.props", true),
                ("/r/packages/../a.targets", true),
                ("/r/packages/x/1.0.0/build/x.targets", false),
                ("/elsewhere/x/1.0.0/build/x.targets", false),
                ("/elsewhere2/x.targets", true),
            ] {
                let found = found(&[(file, source)], &[]);
                assert_eq!(
                    found.is_none(),
                    listed || !own,
                    "{file}: {source}: {found:?}"
                );
            }
        }
    }

    #[test]
    fn every_property_that_orders_the_build_is_looked_for() {
        assert_eq!(
            order_properties().count(),
            LISTS.len() + HOOK_LISTS.len() + 2
        );
        for name in order_properties() {
            let lower = name.to_ascii_lowercase();
            let source =
                format!("<Project><PropertyGroup><{lower}>T</{lower}></PropertyGroup></Project>");
            let found = found(&[("/r/a.props", &source)], &[]).expect(name);
            let name = name.to_string();
            assert_eq!(found.what, Arrangement::OrderProperty { name });
        }
        // One whose name the build works out may be any.
        let source = r#"<Project><Target Name="AfterBuild"><T><Output TaskParameter="P"
            PropertyName="%(X.Identity)" /></T></Target></Project>"#;
        let found = found(&[("/r/a.targets", source)], &[]).expect("a computed name");
        assert!(matches!(found.what, Arrangement::OrderProperty { .. }));
    }
}
