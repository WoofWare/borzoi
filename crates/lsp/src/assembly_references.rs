//! What a project's `<Reference>` items do to the references that we know of.
//!
//! An item can add a DLL to the compiler's references, take one away, or do
//! nothing. Which it does depends on the rest of the project, down to the
//! output of the projects that it references. So a project with one is taken to
//! have references that we don't know, but for two packages that write items of
//! their own, whose files always say the same:
//!
//! - `NETStandard.Library` names each of its DLLs, which the assets file has
//!   given us;
//! - NUnit's adapter names one, if the project turns on NUnit's runner.
//!
//! Those are known only if they're exactly what the package's file writes, and if
//! nothing outside the SDK has a say in what a build makes of them, but for a few
//! packages' build files that we know to do nothing there ([`HARMLESS`]).
//!
//! `reference_items_msbuild_diff` holds both to real builds.

use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::{self, Observer};
use borzoi_msbuild::{ParsedProject, PropertyRead};
use borzoi_verdict::Verdict;

use crate::paths::lexically_normalize;
use crate::project_assets::ResolvedAssemblies;

/// What the `<Reference>` items of the evaluated project come to.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ReferenceItems {
    /// Their names, or `None` if they can't be known.
    names: Option<Vec<String>>,
    /// The documents outside the SDK that have a say in what a build makes of them.
    changed_by: Vec<PathBuf>,
    /// Those of [`HARMLESS`]'s switches that the project may turn on.
    switches: Vec<&'static str>,
    /// The files outside the SDK that hold such an item, though its condition
    /// may not.
    files: Vec<PathBuf>,
    /// The files outside the SDK with an item that a build may take for
    /// [`NUNIT`] before it takes the package's.
    nunit_rivals: Vec<PathBuf>,
    /// Whether something else can add such an item.
    may_have_more_rivals: bool,
}

impl ReferenceItems {
    pub(crate) fn new(project: &ParsedProject) -> ReferenceItems {
        let names = match project.assembly_references_despite_changes() {
            Verdict::Certain(names) => Some(names.to_vec()),
            Verdict::Unknown(why) => {
                tracing::info!(?why, "a project's <Reference> items can't be known");
                None
            }
        };
        let definitions = &project.foreign_definitions;
        let files = definitions.items.get("reference");
        ReferenceItems {
            names,
            files: files.into_iter().flatten().cloned().collect(),
            changed_by: project
                .changes_to_references()
                .map(|(_, by)| by.to_owned())
                .collect(),
            switches: HARMLESS
                .into_iter()
                .filter_map(|(_, switch)| switch)
                .filter(|switch| {
                    let name = switch.to_ascii_lowercase();
                    project.property(switch) != PropertyRead::Unset
                        || definitions.properties.contains_key(&name)
                })
                .collect(),
            nunit_rivals: definitions
                .files_with_candidate(NUNIT)
                .map(Path::to_owned)
                .collect(),
            // The first makes items of what a project puts out. The SDK makes the
            // rest itself, of every file in the folder or in `wwwroot`.
            may_have_more_rivals: definitions.defines_metadata("OutputItemType")
                || project.property("EnableDefaultNoneItems").value() != Some("false")
                || project.property("UsingMicrosoftNETSdkStaticWebAssets") != PropertyRead::Unset,
        }
    }

    /// The items of a project that has none.
    #[cfg(test)]
    pub(crate) fn none() -> ReferenceItems {
        ReferenceItems {
            names: Some(Vec::new()),
            ..ReferenceItems::default()
        }
    }

    /// The DLLs that the items add to those that the project was `restored` with,
    /// or why the references aren't known.
    pub(crate) fn added(
        &self,
        restored: &ResolvedAssemblies,
        observer: &Observer,
    ) -> Result<Vec<PathBuf>, &'static str> {
        const ITEMS: &str = "the project's <Reference> items aren't resolved";
        let names = self.names.as_ref().ok_or(ITEMS)?;
        let is_harmless = |by: &PathBuf| {
            HARMLESS.iter().any(|(package, switch)| {
                restored.package_holds(package, by)
                    && !switch.is_some_and(|switch| self.switches.contains(&switch))
            })
        };
        if !self.changed_by.iter().all(is_harmless) {
            return Err("something outside the SDK may change the project's references");
        }
        let (nunit, others): (Vec<&String>, Vec<&String>) =
            names.iter().partition(|name| *name == NUNIT);
        if !self.are_the_standards(&others, restored) {
            return Err(ITEMS);
        }
        if nunit.is_empty() {
            return Ok(Vec::new());
        }
        // One file of the package's writes this. Nobody else may write any, even
        // under a condition that doesn't hold: it could be the one that we see.
        let (writers, others): (Vec<&PathBuf>, Vec<&PathBuf>) = self
            .files
            .iter()
            .partition(|file| restored.package_holds(NUNIT_PACKAGE, file));
        let ([_], [file]) = (&nunit[..], &writers[..]) else {
            return Err(ITEMS);
        };
        if !(others.iter()).all(|file| restored.package_holds(STANDARD, file)) {
            return Err(ITEMS);
        }
        let dll = file.with_file_name(format!("{NUNIT}.dll"));
        let is_there_already = (restored.package_dlls.iter())
            .chain(&restored.framework_dlls)
            .any(|library| library.file_name() == dll.file_name());
        // The package's own has the same DLL, where its runner isn't on.
        let has_rival =
            self.may_have_more_rivals || self.nunit_rivals.iter().any(|rival| rival != *file);
        if is_there_already || has_rival || !observed::is_file(observer, &dll) {
            return Err(ITEMS);
        }
        Ok(vec![dll])
    }

    /// Whether `names` are the .NET Standard's DLLs that the project was `restored`
    /// with: every one, once each, and nothing else. The package writes them all
    /// or none, so then nobody has added one.
    ///
    /// .NET Standard 2.1 has its DLLs from the SDK, and the package's may be there
    /// too, where another package asks for it. A build then drops each of those for
    /// the newer one of its name.
    fn are_the_standards(&self, names: &[&String], restored: &ResolvedAssemblies) -> bool {
        let sorted = |mut dlls: Vec<PathBuf>| {
            dlls.sort();
            dlls
        };
        let standard = restored
            .framework_dlls
            .iter()
            .filter(|dll| restored.package_holds(STANDARD, dll))
            .map(|dll| lexically_normalize(dll));
        let names: Vec<PathBuf> = sorted(
            names
                .iter()
                .map(|name| lexically_normalize(Path::new(name)))
                .collect(),
        );
        let standard: Vec<PathBuf> = sorted(standard.collect());
        let are_replaced = || {
            standard.is_empty()
                && names.windows(2).all(|pair| pair[0] != pair[1])
                && names.iter().all(|name| {
                    let mut dlls = restored.framework_dlls.iter();
                    restored.package_holds(STANDARD, name)
                        && dlls.any(|dll| dll.file_name() == name.file_name())
                })
        };
        names == standard || are_replaced()
    }
}

/// The adapter's name, and its DLL's. It isn't an F# one, and all that it
/// declares is in `NUnit.VisualStudio.TestAdapter`, so its place among the
/// references makes no difference.
const NUNIT: &str = "NUnit3.TestAdapter";

/// The adapter's package, and the one that has the .NET Standard's DLLs.
const NUNIT_PACKAGE: &str = "nunit3testadapter";
const STANDARD: &str = "netstandard.library";

/// Packages whose build files touch the references, but not the compiler's, and
/// the property that turns that on, if there's one:
///
/// - the SDK adds this one itself, to trim a program as it's published;
/// - Avalonia's lets a project use its internals.
const HARMLESS: [(&str, Option<&str>); 2] = [
    ("microsoft.net.illink.tasks", None),
    ("avalonia", Some("AvaloniaAccessUnstablePrivateApis")),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observed::Unobserved;

    /// Each thing that makes a package's items ones that we know, taken away.
    #[test]
    fn only_two_packages_own_items_are_known() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let nunit = root.join("nunit3testadapter/5.0.0/build/netcoreapp3.1");
        std::fs::create_dir_all(&nunit).unwrap();
        let dll = nunit.join("NUnit3.TestAdapter.dll");
        std::fs::write(&dll, "").unwrap();
        let targets = nunit.join("NUnit3TestAdapter.targets");
        let build = root.join("netstandard.library/2.0.3/build/netstandard2.0");
        let standard = build.join("NETStandard.Library.targets");
        let [first, second] = ["ref/netstandard.dll", "ref/System.dll"].map(|dll| build.join(dll));
        let [netstandard, system] = [&first, &second].map(|dll| dll.to_str().unwrap());
        let restored = |framework_dlls: &[&Path]| ResolvedAssemblies {
            package_dlls: vec![PathBuf::from("/x/Package.dll")],
            package_folders: vec![root.to_owned()],
            package_paths: [
                ("nunit3testadapter", "nunit3testadapter/5.0.0"),
                ("netstandard.library", "netstandard.library/2.0.3"),
                ("avalonia", "avalonia/12.0.0"),
                (
                    "microsoft.net.illink.tasks",
                    "microsoft.net.illink.tasks/10.0.0",
                ),
            ]
            .map(|(id, path)| (id.to_owned(), path.to_owned()))
            .into(),
            framework_dlls: framework_dlls.iter().map(|&dll| dll.to_owned()).collect(),
            project_ref_tfms: Default::default(),
            project_ref_assembly_names: Default::default(),
        };
        let core = restored(&[Path::new("/packs/System.Xml.dll")]);
        let both = restored(&[&first, &second]);
        let items = |names: &[&str], files: &[&Path]| ReferenceItems {
            names: Some(names.iter().map(|&name| name.to_owned()).collect()),
            files: files.iter().map(|&file| file.to_owned()).collect(),
            changed_by: Vec::new(),
            switches: Vec::new(),
            nunit_rivals: vec![targets.clone()],
            may_have_more_rivals: false,
        };
        let added = |items: &ReferenceItems, restored| {
            let observer = Unobserved::Harness.msbuild_observer();
            items.added(restored, &observer).ok()
        };
        let project = Path::new("/project/App.fsproj");

        // No items, whatever there would be if a condition held.
        assert_eq!(added(&items(&[], &[]), &core), Some(vec![]));
        assert_eq!(
            added(&items(&[], &[project, &targets]), &core),
            Some(vec![])
        );
        // The .NET Standard's, all of them and no more.
        let whole = [system, netstandard];
        assert_eq!(added(&items(&whole, &[&standard]), &both), Some(vec![]));
        assert_eq!(added(&items(&[], &[&standard]), &both), None);
        assert_eq!(added(&items(&[netstandard], &[&standard]), &both), None);
        let twice = [system, netstandard, system];
        assert_eq!(added(&items(&twice, &[&standard]), &both), None);
        assert_eq!(
            added(&items(&whole, &[&standard, project]), &both),
            Some(vec![])
        );
        assert_eq!(added(&items(&["System.Xml"], &[&standard]), &core), None);
        // .NET Standard 2.1's DLLs are the SDK's, and replace the package's.
        let newer = ["/packs/ref/netstandard.dll", "/packs/ref/System.dll"].map(Path::new);
        let replaced = restored(&newer);
        assert_eq!(added(&items(&whole, &[&standard]), &replaced), Some(vec![]));
        let one_newer = restored(&newer[..1]);
        assert_eq!(added(&items(&whole, &[&standard]), &one_newer), None);
        assert_eq!(added(&items(&twice, &[&standard]), &replaced), None);
        assert_eq!(
            added(&items(&["/x/System.dll"], &[project]), &replaced),
            None
        );
        // Something else has a say, but for two packages' files.
        let changed = |by: &Path, switches: &[&'static str]| {
            let mut items = items(&[], &[]);
            items.changed_by = vec![by.to_owned()];
            items.switches = switches.to_vec();
            added(&items, &core).is_none()
        };
        let avalonia = root.join("avalonia/12.0.0/build/AvaloniaPrivateApis.targets");
        let trimmer = root.join("microsoft.net.illink.tasks/10.0.0/build/A.targets");
        let private_apis = "AvaloniaAccessUnstablePrivateApis";
        assert!(changed(project, &[]));
        assert!(changed(&targets, &[]));
        assert!(!changed(&avalonia, &[]));
        assert!(changed(&avalonia, &[private_apis]));
        assert!(!changed(&trimmer, &[private_apis]));
        // NUnit's.
        let adapter = items(&[NUNIT], &[&targets]);
        assert_eq!(added(&adapter, &core), Some(vec![dll.clone()]));
        let and_standard = items(&[NUNIT, system, netstandard], &[&targets, &standard]);
        assert_eq!(added(&and_standard, &both), Some(vec![dll.clone()]));
        for (names, files) in [
            (&[NUNIT][..], &[&*targets, project][..]),
            (&[NUNIT], &[project]),
            (&[NUNIT], &[]),
            (&[NUNIT, NUNIT], &[&targets]),
            (&["System.Xml"], &[&targets]),
            (&[NUNIT], &[&standard]),
        ] {
            assert_eq!(
                added(&items(names, files), &core),
                None,
                "{names:?} {files:?}"
            );
        }
        // A folder of another version, with a DLL of the name.
        let other = root.join("nunit3testadapter/6.0.0/NUnit3TestAdapter.targets");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(other.with_file_name("NUnit3.TestAdapter.dll"), "").unwrap();
        let mut others = items(&[NUNIT], &[&other]);
        others.nunit_rivals.clear();
        assert_eq!(added(&others, &core), None);
        let held = restored(&[Path::new("/x/NUnit3.TestAdapter.dll")]);
        assert_eq!(added(&adapter, &held), None);
        let mut rival = items(&[NUNIT], &[&targets]);
        rival.may_have_more_rivals = true;
        assert_eq!(added(&rival, &core), None);
        let mut rival = items(&[NUNIT], &[&targets]);
        rival.nunit_rivals.push(project.to_owned());
        assert_eq!(added(&rival, &core), None);
        std::fs::remove_file(&dll).unwrap();
        assert_eq!(added(&adapter, &core), None);
        assert_eq!(added(&ReferenceItems::default(), &core), None);
    }

    /// A switch may be on wherever it's written, and a project that the SDK gives
    /// items of files may have another adapter among them.
    #[test]
    fn a_switch_may_be_on_wherever_it_is_written() {
        let root = tempfile::tempdir().unwrap();
        let items = |properties: &str| {
            let path = root.path().join("App.fsproj");
            let text = format!("<Project><PropertyGroup>{properties}</PropertyGroup></Project>");
            std::fs::write(&path, text).unwrap();
            let workspace = crate::workspace::Workspace::new();
            workspace.assembly_references(&path, &workspace.reads_begin())
        };
        let off = "<EnableDefaultNoneItems>false</EnableDefaultNoneItems>";
        let switch = "AvaloniaAccessUnstablePrivateApis";
        for (properties, switches, more_rivals) in [
            (String::new(), vec![], true),
            (off.to_owned(), vec![], false),
            (
                format!("{off}<{switch}>true</{switch}>"),
                vec![switch],
                false,
            ),
            (
                format!("{off}<{switch} Condition=\"false\">true</{switch}>"),
                vec![switch],
                false,
            ),
            (
                format!(
                    "{off}<UsingMicrosoftNETSdkStaticWebAssets>true</UsingMicrosoftNETSdkStaticWebAssets>"
                ),
                vec![],
                true,
            ),
        ] {
            let items = items(&properties);
            assert_eq!(items.switches, switches, "{properties}");
            assert_eq!(items.may_have_more_rivals, more_rivals, "{properties}");
        }
    }

    /// The items of a build that isn't the one we serve aren't the project's.
    #[test]
    fn a_build_that_is_not_served_has_no_known_items() {
        let root = tempfile::tempdir().unwrap();
        let items = |attribute: &str| {
            let path = root.path().join("App.fsproj");
            let text = format!(
                "<Project {attribute}><PropertyGroup>\
                 <TargetFrameworks>net10.0;net9.0</TargetFrameworks></PropertyGroup></Project>"
            );
            std::fs::write(&path, text).unwrap();
            let workspace = crate::workspace::Workspace::new();
            workspace.assembly_references(&path, &workspace.reads_begin())
        };
        assert_eq!(items("").names, Some(Vec::new()));
        let local = "TreatAsLocalProperty=\"TargetFramework\"";
        assert_eq!(items(local).names, None);
    }
}
