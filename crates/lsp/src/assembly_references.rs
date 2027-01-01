//! What a project's `<Reference>` items add to the references that we know of.
//!
//! An item can add a DLL to the compiler's references, take one away, or do
//! nothing. Which it does depends on the rest of the project, down to the output of
//! the projects that it references. So a project with one is taken to have references
//! that we don't know, unless a restored package's own file wrote it. Two kinds of
//! those we do know:
//!
//! - `NETStandard.Library` writes one for each of its DLLs, and a project for .NET
//!   Standard 2.0 has no others. Those are DLLs that the assets file has given us, so
//!   they add nothing.
//! - Another package's item whose `HintPath` is a DLL of the same package adds it, if
//!   the item has that DLL's name and nothing else that a build might go by, and no
//!   other DLL on the list has its file name or its assembly's. NUnit's adapter is one, where its runner is
//!   on, and a DLL of MSTest's that has `TestContext`.
//!
//! The SDK writes some for .NET Framework, such as `System`, so a project for that is one
//! of those that we don't know.
//!
//! This is about the build that we serve: `Debug` for `AnyCPU`, without the options of
//! a `Directory.Build.rsp`. An item that's only in another build isn't seen.
//!
//! Nothing is claimed of any other input. What a target does isn't seen: it can add
//! a `<Reference>` or remove one. Nor is any item that the SDK makes references of by
//! another name, such as `ReferencePath` or `TransitiveFrameworkReference`, a `-r:` in
//! `OtherFlags`, or a property of the SDK's, such as `AssemblySearchPaths`. So it isn't
//! seen if a project has a `Content` or `None` DLL with the name of a package's: a
//! build looks among those before it reads a `HintPath`. And whether the DLLs that we list are the right ones is another question.
//!
//! `reference_items_msbuild_diff` holds this to MSBuild's own evaluation.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use borzoi_msbuild::{AssemblyReference, ParsedProject};
use borzoi_verdict::Verdict;

use crate::paths::lexically_normalize;
use crate::project_assets::ResolvedAssemblies;

/// The `<Reference>` items of the evaluated project.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ReferenceItems {
    /// `None` if they can't be known.
    items: Option<Vec<AssemblyReference>>,
}

impl ReferenceItems {
    pub(crate) fn of(project: &ParsedProject) -> ReferenceItems {
        let items = match project.assembly_references() {
            Verdict::Certain(items) => Some(items.to_vec()),
            Verdict::Unknown(why) => {
                tracing::info!(?why, "a project's <Reference> items can't be known");
                None
            }
        };
        ReferenceItems { items }
    }

    /// The items of a project that has none.
    #[cfg(test)]
    pub(crate) fn none() -> ReferenceItems {
        ReferenceItems {
            items: Some(Vec::new()),
        }
    }

    /// The DLLs that the items add to the ones that the project was `restored` with and
    /// those of its `projects`, or `None` if we can't know.
    pub(crate) fn added(
        &self,
        restored: &ResolvedAssemblies,
        projects: &[PathBuf],
    ) -> Option<Vec<PathBuf>> {
        let (standards, others): (Vec<_>, Vec<_>) = self
            .items
            .as_ref()?
            .iter()
            .partition(|item| restored.package_holds(STANDARD, &item.defined_in));
        if !are_the_standards(&standards, restored) {
            return None;
        }
        let added: Vec<PathBuf> = others
            .iter()
            .map(|item| packages_own(item, restored))
            .collect::<Option<_>>()?;
        // A build can drop one of two files of one name. It can drop one of two of one
        // assembly too, which is found where the DLLs are read, as is one that isn't there.
        let listed = (restored.package_dlls.iter())
            .chain(&restored.framework_dlls)
            .chain(projects);
        let mut names: HashSet<String> = listed.map(|dll| caseless_name(dll)).collect();
        (added.iter())
            .all(|dll| names.insert(caseless_name(dll)))
            .then_some(added)
    }
}

/// Whether `items`, which `NETStandard.Library` wrote, are exactly the ones for the DLLs
/// of its own that the project was `restored` with.
///
/// .NET Standard 2.1 has its DLLs from the SDK, and the package's may be there too,
/// where another package asks for it. A build drops each of those for the newer one of
/// its name.
fn are_the_standards(items: &[&AssemblyReference], restored: &ResolvedAssemblies) -> bool {
    let mut names: Vec<PathBuf> = items
        .iter()
        .map(|item| lexically_normalize(Path::new(&item.name)))
        .collect();
    names.sort();
    let mut listed: Vec<PathBuf> = restored
        .framework_dlls
        .iter()
        .filter(|dll| restored.package_holds(STANDARD, dll))
        .map(|dll| lexically_normalize(dll))
        .collect();
    listed.sort();
    let are_replaced = || {
        names.iter().all(|name| {
            let mut dlls = restored.framework_dlls.iter();
            dlls.any(|dll| dll.file_name() == name.file_name())
        })
    };
    names == listed || (listed.is_empty() && are_replaced())
}

/// The DLL that `item` adds, if a restored package's file wrote it and its `HintPath` is
/// a DLL of the same package.
fn packages_own(item: &AssemblyReference, restored: &ResolvedAssemblies) -> Option<PathBuf> {
    let mut packages = restored.package_paths.keys();
    let package = packages.find(|id| restored.package_holds(id, &item.defined_in))?;
    let dll = Path::new(item.hint_path.as_ref()?);
    // A build takes the item for another DLL if it has that one's name: a library's of a
    // package, whose DLL then stands in for this one. And of an assembly's full name, it
    // holds the version against the DLL's. Of an item with its own DLL's name it does
    // neither.
    let is_its_own = restored.package_holds(package, dll)
        && dll.extension().is_some_and(|extension| extension == "dll")
        && dll.file_stem().is_some_and(|stem| *stem == *item.name);
    is_its_own.then(|| dll.to_owned())
}

/// The name of a DLL's file, the same for any two that a build may take for one.
fn caseless_name(dll: &Path) -> String {
    let name = dll.file_name().unwrap_or_default().to_string_lossy();
    name.to_uppercase().to_lowercase()
}

/// The id of the package that has the .NET Standard's DLLs, in lower case.
const STANDARD: &str = "netstandard.library";

#[cfg(test)]
mod tests {
    use super::*;

    /// Each thing that makes the package's items add nothing, taken away.
    #[test]
    fn only_the_standards_own_items_add_nothing() {
        let build = Path::new("/packages/netstandard.library/2.0.3/build/netstandard2.0");
        let [first, second] = ["ref/netstandard.dll", "ref/System.dll"].map(|dll| build.join(dll));
        let restored = |framework_dlls: &[&Path]| ResolvedAssemblies {
            package_dlls: vec![PathBuf::from("/x/Package.dll")],
            package_folders: vec![PathBuf::from("/packages/")],
            package_paths: [(STANDARD.to_owned(), "netstandard.library/2.0.3".to_owned())].into(),
            framework_dlls: framework_dlls.iter().map(|&dll| dll.to_owned()).collect(),
            project_ref_tfms: Default::default(),
            project_ref_assembly_names: Default::default(),
        };
        let targets = build.join("NETStandard.Library.targets");
        let items = |items: &[(&Path, &Path)]| ReferenceItems {
            items: Some(
                items
                    .iter()
                    .map(|(name, by)| AssemblyReference {
                        name: name.to_str().unwrap().to_owned(),
                        hint_path: None,
                        defined_in: by.to_path_buf(),
                    })
                    .collect(),
            ),
        };
        let adds_nothing = |items: &ReferenceItems, restored: &ResolvedAssemblies| {
            items.added(restored, &[]) == Some(Vec::new())
        };
        let (first, second, targets) = (&*first, &*second, &*targets);
        let whole = items(&[(second, targets), (first, targets)]);
        let standard = restored(&[first, second]);
        let net = restored(&[Path::new("/packs/System.dll")]);
        assert!(adds_nothing(&ReferenceItems::none(), &net));
        assert!(adds_nothing(&whole, &standard));
        assert!(!adds_nothing(&ReferenceItems::default(), &net));
        // One is gone, or there twice, or the project writes it.
        let project = Path::new("/project/App.fsproj");
        for others in [
            &[][..],
            &[(first, targets)],
            &[(first, targets), (second, targets), (second, targets)],
            &[(first, targets), (second, project)],
            &[
                (first, targets),
                (second, targets),
                (Path::new("Other"), project),
            ],
        ] {
            assert!(!adds_nothing(&items(others), &standard), "{others:?}");
        }
        // A folder of another version isn't the restored package's.
        let other = Path::new("/packages/netstandard.library/1.6.1/A.targets");
        assert!(!adds_nothing(
            &items(&[(first, other), (second, other)]),
            &standard
        ));
        // .NET Standard 2.1's are the SDK's own.
        let newer = ["/packs/ref/netstandard.dll", "/packs/ref/System.dll"].map(Path::new);
        assert!(adds_nothing(&whole, &restored(&newer)));
        assert!(!adds_nothing(&whole, &restored(&newer[..1])));
        assert!(!adds_nothing(
            &items(&[(first, project)]),
            &restored(&newer)
        ));
    }

    /// A build takes two files for one whatever their case, and wherever they come from.
    #[test]
    fn a_dll_with_the_name_of_another_is_not_known() {
        let build = Path::new("/packages/extra/1.0.0/build");
        let dll = build.join("Extra.dll");
        let items = ReferenceItems {
            items: Some(vec![AssemblyReference {
                name: "Extra".to_owned(),
                hint_path: Some(dll.to_str().unwrap().to_owned()),
                defined_in: build.join("Extra.targets"),
            }]),
        };
        let added = |[package, framework, project]: [&str; 3]| {
            let restored = ResolvedAssemblies {
                package_dlls: vec![PathBuf::from(package)],
                package_folders: vec![PathBuf::from("/packages")],
                package_paths: [("extra".to_owned(), "extra/1.0.0".to_owned())].into(),
                framework_dlls: vec![PathBuf::from(framework)],
                project_ref_tfms: Default::default(),
                project_ref_assembly_names: Default::default(),
            };
            items.added(&restored, &[PathBuf::from(project)])
        };
        assert_eq!(
            added(["/a.dll", "/b.dll", "/c.dll"]),
            Some(vec![dll.clone()])
        );
        assert_eq!(added(["/EXTRA.dll", "/b.dll", "/c.dll"]), None);
        assert_eq!(added(["/a.dll", "/EXTRA.dll", "/c.dll"]), None);
        assert_eq!(added(["/a.dll", "/b.dll", "/EXTRA.dll"]), None);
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
            workspace.reference_items(&path, &workspace.reads_begin())
        };
        assert_eq!(items(""), ReferenceItems::none());
        let local = "TreatAsLocalProperty=\"TargetFramework\"";
        assert_eq!(items(local), ReferenceItems::default());
    }
}
