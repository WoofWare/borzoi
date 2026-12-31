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
//! `reference_items_msbuild_diff` holds both to real builds.

use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::{self, Observer};
use borzoi_msbuild::{AssemblyReferencesUnknown, ForeignDefinitions};
use borzoi_verdict::Verdict;

use crate::paths::{lexically_normalize, paths_equal};

/// What the `<Reference>` items of the evaluated project come to.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ReferenceItems {
    /// Their names, or `None` if they can't be known. It's also `None` where
    /// something else has a say in what a build makes of them.
    names: Option<Vec<String>>,
    /// The files outside the SDK that hold such an item, though its condition
    /// may not.
    files: Vec<PathBuf>,
}

impl ReferenceItems {
    pub(crate) fn new(
        names: Verdict<&[String], AssemblyReferencesUnknown>,
        definitions: &ForeignDefinitions,
    ) -> ReferenceItems {
        let names = match names {
            Verdict::Certain(names) => Some(names.to_vec()),
            Verdict::Unknown(why) => {
                tracing::info!(?why, "a project's <Reference> items can't be known");
                None
            }
        };
        let files = definitions.items.get("reference");
        ReferenceItems {
            names,
            files: files.into_iter().flatten().cloned().collect(),
        }
    }

    /// The items of a project that has none.
    #[cfg(test)]
    pub(crate) fn none() -> ReferenceItems {
        ReferenceItems {
            names: Some(Vec::new()),
            files: Vec::new(),
        }
    }

    /// The DLLs that the items add to `libraries`, the ones of the project's
    /// packages and of its framework, or why the references aren't known.
    pub(crate) fn added(
        &self,
        libraries: &[PathBuf],
        observer: &Observer,
    ) -> Result<Vec<PathBuf>, &'static str> {
        const ITEMS: &str = "the project's <Reference> items aren't resolved";
        let mut names: Vec<&String> = self.names.as_ref().ok_or(ITEMS)?.iter().collect();
        // Each of these is there once, or somebody else names it too.
        for dll in libraries
            .iter()
            .filter(|dll| in_package(dll, "netstandard.library"))
        {
            if let Some(at) = names.iter().position(|name| {
                paths_equal(
                    &lexically_normalize(Path::new(name)),
                    &lexically_normalize(dll),
                )
            }) {
                names.swap_remove(at);
            }
        }
        let nunit = match names[..] {
            [] => return Ok(Vec::new()),
            [name] if name == NUNIT => {
                let mut others = self
                    .files
                    .iter()
                    .filter(|file| !in_package(file, "netstandard.library"));
                match (others.next(), others.next()) {
                    (Some(file), None) if in_package(file, "nunit3testadapter") => file,
                    _ => return Err(ITEMS),
                }
            }
            _ => return Err(ITEMS),
        };
        let dll = nunit.with_file_name(format!("{NUNIT}.dll"));
        let is_there_already = libraries
            .iter()
            .any(|library| library.file_name() == dll.file_name());
        if is_there_already || !observed::is_file(observer, &dll) {
            return Err(ITEMS);
        }
        Ok(vec![dll])
    }
}

/// The adapter's name, and its DLL's. It isn't an F# one, and all that it
/// declares is in `NUnit.VisualStudio.TestAdapter`, so its place among the
/// references makes no difference.
const NUNIT: &str = "NUnit3.TestAdapter";

/// Whether `file` is in the package `id`, in a folder of packages: in
/// `<id>/<version>/`, however deep.
fn in_package(file: &Path, id: &str) -> bool {
    file.ancestors()
        .skip(1)
        .filter_map(Path::parent)
        .any(|folder| folder.file_name().is_some_and(|name| name == id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observed::Unobserved;

    /// Each thing that makes NUnit's item one that we know, taken away.
    #[test]
    fn only_nunits_own_item_adds_a_dll() {
        let root = tempfile::tempdir().unwrap();
        let folder = root
            .path()
            .join("nunit3testadapter/5.0.0/build/netcoreapp3.1");
        std::fs::create_dir_all(&folder).unwrap();
        let dll = folder.join("NUnit3.TestAdapter.dll");
        std::fs::write(&dll, "").unwrap();
        let targets = folder.join("NUnit3TestAdapter.targets");
        let standard = root
            .path()
            .join("netstandard.library/2.0.3/build/netstandard2.0/ref/System.dll");
        let library = |name: &str| vec![standard.clone(), PathBuf::from(name)];
        let added = |names: &[&str], files: &[&Path], libraries: &[PathBuf]| {
            let items = ReferenceItems {
                names: Some(names.iter().map(|&name| name.to_owned()).collect()),
                files: files.iter().map(|&file| file.to_owned()).collect(),
            };
            let observer = Unobserved::Harness.msbuild_observer();
            items.added(libraries, &observer).ok()
        };
        let others = library("/packs/System.Xml.dll");
        let system = standard.to_str().unwrap();
        let project = Path::new("/project/App.fsproj");
        assert_eq!(added(&[], &[], &others), Some(vec![]));
        assert_eq!(added(&[], &[project, &targets], &others), Some(vec![]));
        assert_eq!(added(&[system], &[&standard], &others), Some(vec![]));
        let nunit = [NUNIT];
        assert_eq!(added(&nunit, &[&targets], &others), Some(vec![dll.clone()]));
        assert_eq!(
            added(&[NUNIT, system], &[&targets, &standard], &others),
            Some(vec![dll.clone()])
        );

        assert_eq!(added(&nunit, &[&targets, project], &others), None);
        assert_eq!(added(&nunit, &[project], &others), None);
        assert_eq!(added(&nunit, &[], &others), None);
        // One that has a DLL of the name beside it, but isn't NUnit's.
        let own = root.path().join("own/Own.targets");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(own.with_file_name("NUnit3.TestAdapter.dll"), "").unwrap();
        assert_eq!(added(&nunit, &[&own], &others), None);
        assert_eq!(added(&[NUNIT, NUNIT], &[&targets], &others), None);
        assert_eq!(added(&[system, system], &[&standard], &others), None);
        assert_eq!(added(&["System.Xml"], &[&targets], &others), None);
        assert_eq!(added(&["/packs/System.Xml.dll"], &[project], &others), None);
        let held = library("/x/NUnit3.TestAdapter.dll");
        assert_eq!(added(&nunit, &[&targets], &held), None);
        std::fs::remove_file(&dll).unwrap();
        assert_eq!(added(&nunit, &[&targets], &others), None);

        let unknown = ReferenceItems::default();
        let observer = Unobserved::Harness.msbuild_observer();
        assert!(unknown.added(&others, &observer).is_err());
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
        assert_eq!(items(""), ReferenceItems::none());
        let local = "TreatAsLocalProperty=\"TargetFramework\"";
        assert_eq!(items(local), ReferenceItems::default());
    }
}
