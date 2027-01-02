//! What a project's `<Reference>` items add to the references that we know of.
//!
//! An item can add a DLL to the compiler's references, take one away, or do
//! nothing. Which it does depends on the rest of the project, down to the output of
//! the projects that it references. So a project with one is taken to have references
//! that we don't know, unless a restored package's own file wrote it. Two kinds of
//! those we do know:
//!
//! - `NETStandard.Library` 2.0.3 writes one for each of its DLLs ([`standards_own`]),
//!   and a project for .NET Standard 2.0 has no others. Those are DLLs that the assets
//!   file has given us, so they add nothing.
//! - Another package's item of one narrow shape adds its DLL ([`packages_own`]), if no
//!   other file on the list has that one's name (whatever its extension) or its
//!   assembly's. NUnit's adapter is
//!   one, where its runner is on, and a DLL of MSTest's that has `TestContext`.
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
        let mut standards = Vec::new();
        let mut added = Vec::new();
        for item in self.items.as_ref()? {
            if restored.package_holds(STANDARD, &item.defined_in) {
                standards.push(standards_own(item, restored)?);
            } else {
                added.push(packages_own(item, restored)?);
            }
        }
        if !are_the_standards(standards, restored) {
            return None;
        }
        // A build can drop one of two files of one name, whatever their extensions. It can drop one of two of one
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

/// Whether `dlls`, which the items of `NETStandard.Library` name, are exactly the ones of
/// its own that the project was `restored` with.
///
/// .NET Standard 2.1 has its DLLs from the SDK, and the package's may be there too,
/// where another package asks for it. A build drops each of those for the newer one of
/// its name.
fn are_the_standards(mut dlls: Vec<PathBuf>, restored: &ResolvedAssemblies) -> bool {
    dlls.sort();
    let mut listed: Vec<PathBuf> = restored
        .framework_dlls
        .iter()
        .map(|dll| lexically_normalize(dll))
        .filter(|dll| restored.package_holds(STANDARD, dll))
        .collect();
    listed.sort();
    let are_replaced = || {
        dlls.iter().all(|dll| {
            let mut frameworks = restored.framework_dlls.iter();
            frameworks.any(|framework| framework.file_name() == dll.file_name())
        })
    };
    dlls == listed || (listed.is_empty() && are_replaced())
}

/// The DLL that `item` of `NETStandard.Library` names, if that's the published 2.0.3, and
/// nothing has given the item more metadata than that package does.
fn standards_own(item: &AssemblyReference, restored: &ResolvedAssemblies) -> Option<PathBuf> {
    let metadata = item.metadata.as_ref()?;
    let package = restored.packages.get(STANDARD)?;
    let is_published = package.sha512.as_deref() == Some(PUBLISHED_STANDARD);
    let is_as_written = metadata
        .keys()
        .all(|name| STANDARDS_METADATA.contains(&&**name));
    (is_published && is_as_written).then(|| without_dots(&item.name))
}

/// The hash of the contents of `NETStandard.Library` 2.0.3, as nuget.org has it. Anyone can
/// give a package of their own that id and version.
const PUBLISHED_STANDARD: &str =
    "st47PosZSHrjECdjeIzZQbzivYBJFv6P2nv4cj2ypdI204DO+vZ7l5raGMiX4eXMJ53RfOIg+/s4DHVZ54Nu2A==";

/// The metadata of the items in `NETStandard.Library`, in lower case.
const STANDARDS_METADATA: [&str; 5] = [
    "private",
    "visible",
    "nugetpackageid",
    "nugetpackageversion",
    "facade",
];

/// The DLL that `item` adds, if it has the one shape of which we know what a build makes:
///
/// - a restored package's file wrote it, and its `HintPath` is a DLL in that package;
/// - its name is a simple one, and that DLL's. A build takes an item with the name of a
///   package's library for that library, and reads a version in a name that has one;
/// - it has nothing else that a build might go by.
fn packages_own(item: &AssemblyReference, restored: &ResolvedAssemblies) -> Option<PathBuf> {
    let metadata = item.metadata.as_ref()?;
    let mut packages = restored.packages.keys();
    let package = packages.find(|id| restored.package_holds(id, &item.defined_in))?;
    let hint_path = metadata.get("hintpath")?;
    // A build reads what's escaped in a `HintPath` a second time.
    let is_plain = !hint_path.contains('%');
    let is_named_by_it =
        is_simple(&item.name) && hint_path.ends_with(&format!("/{}.dll", item.name));
    let has_its_shape = metadata
        .keys()
        .all(|name| ADDED_ONES_METADATA.contains(&&**name));
    let dll = without_dots(hint_path);
    (restored.package_holds(package, &dll) && is_plain && is_named_by_it && has_its_shape)
        .then_some(dll)
}

/// `path` as a build takes it: it works out every `..` before it opens anything, so
/// `link/..` is nothing, wherever the link leads. Nothing may use `path` itself.
fn without_dots(path: &str) -> PathBuf {
    lexically_normalize(Path::new(path))
}

/// The metadata that an item which adds a DLL may have, in lower case. None but the first
/// has a say in what the compiler gets.
const ADDED_ONES_METADATA: [&str; 4] = ["hintpath", "private", "copytooutputdirectory", "visible"];

/// Whether `name` is an assembly's name that can't be read as anything else.
fn is_simple(name: &str) -> bool {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    !name.is_empty() && name.chars().all(is_plain)
}

/// The name of an assembly's file without its extension, the same for any two that a
/// build may take for one: a package's `Example.exe` comes before an item `Example`.
fn caseless_name(dll: &Path) -> String {
    let name = dll.file_stem().unwrap_or_default().to_string_lossy();
    name.to_uppercase().to_lowercase()
}

/// The id of the package that has the .NET Standard's DLLs, in lower case.
const STANDARD: &str = "netstandard.library";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_assets::RestoredPackage;
    use std::collections::BTreeMap;

    fn standards_metadata() -> BTreeMap<String, String> {
        [
            ("private", "false"),
            ("visible", "false"),
            ("nugetpackageid", "NETStandard.Library"),
            ("nugetpackageversion", "2.0.3"),
            ("facade", "true"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .into()
    }

    fn published(path: &str) -> RestoredPackage {
        RestoredPackage {
            path: path.to_owned(),
            sha512: Some(PUBLISHED_STANDARD.to_owned()),
        }
    }

    /// Each thing that makes the package's items add nothing, taken away.
    #[test]
    fn only_the_standards_own_items_add_nothing() {
        let build = Path::new("/packages/netstandard.library/2.0.3/build/netstandard2.0");
        let [first, second] = ["ref/netstandard.dll", "ref/System.dll"].map(|dll| build.join(dll));
        let restored = |framework_dlls: &[&Path]| ResolvedAssemblies {
            package_dlls: vec![PathBuf::from("/x/Package.dll")],
            package_folders: vec![PathBuf::from("/packages/")],
            packages: [(STANDARD.to_owned(), published("netstandard.library/2.0.3"))].into(),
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
                        metadata: Some(standards_metadata()),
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

    /// A package can have the id and the version of `NETStandard.Library` and not be the
    /// published one. And a project can change what the real one writes.
    #[test]
    fn only_the_published_package_is_the_standards() {
        let adds_nothing = |sha512: Option<&str>, metadata: Option<BTreeMap<String, String>>| {
            let build = Path::new("/packages/netstandard.library/2.0.3/build/netstandard2.0");
            let package = RestoredPackage {
                sha512: sha512.map(str::to_owned),
                ..published("netstandard.library/2.0.3")
            };
            let restored = ResolvedAssemblies {
                package_folders: vec![PathBuf::from("/packages")],
                packages: [(STANDARD.to_owned(), package)].into(),
                framework_dlls: vec![PathBuf::from("/packs/System.dll")],
                ..ResolvedAssemblies::default()
            };
            let items = ReferenceItems {
                items: Some(vec![AssemblyReference {
                    name: build.join("ref/System.dll").to_str().unwrap().to_owned(),
                    metadata,
                    defined_in: build.join("NETStandard.Library.targets"),
                }]),
            };
            items.added(&restored, &[]) == Some(Vec::new())
        };
        let written = standards_metadata();
        assert!(adds_nothing(
            Some(PUBLISHED_STANDARD),
            Some(written.clone())
        ));
        for other in [None, Some(""), Some("Mine==")] {
            assert!(!adds_nothing(other, Some(written.clone())), "{other:?}");
        }
        assert!(!adds_nothing(Some(PUBLISHED_STANDARD), None));
        for name in ["hintpath", "copytooutputdirectory"] {
            let mut more = written.clone();
            more.insert(name.to_owned(), "Never".to_owned());
            assert!(
                !adds_nothing(Some(PUBLISHED_STANDARD), Some(more)),
                "{name}"
            );
        }
    }

    /// A build takes two files for one whatever their case, and wherever they come from.
    #[test]
    fn a_dll_with_the_name_of_another_is_not_known() {
        let build = Path::new("/packages/extra/1.0.0/build");
        let dll = build.join("Extra.dll");
        let items = |other: &str| {
            let metadata = [("hintpath", dll.to_str().unwrap()), (other, "false")];
            let owned = |(name, value): (&str, &str)| (name.to_owned(), value.to_owned());
            ReferenceItems {
                items: Some(vec![AssemblyReference {
                    name: "Extra".to_owned(),
                    metadata: Some(metadata.map(owned).into()),
                    defined_in: build.join("Extra.targets"),
                }]),
            }
        };
        let added_with = |other: &str, [package, framework, project]: [&str; 3]| {
            let restored = ResolvedAssemblies {
                package_dlls: vec![PathBuf::from(package)],
                package_folders: vec![PathBuf::from("/packages")],
                packages: [("extra".to_owned(), published("extra/1.0.0"))].into(),
                framework_dlls: vec![PathBuf::from(framework)],
                project_ref_tfms: Default::default(),
                project_ref_assembly_names: Default::default(),
            };
            items(other).added(&restored, &[PathBuf::from(project)])
        };
        let added = |listed| added_with("private", listed);
        // What we read of an item for the .NET Standard has no place on one of these.
        let listed = ["/a.dll", "/b.dll", "/c.dll"];
        for other in ["facade", "nugetpackageid", "version"] {
            assert_eq!(added_with(other, listed), None, "{other}");
        }
        assert_eq!(
            added(["/a.dll", "/b.dll", "/c.dll"]),
            Some(vec![dll.clone()])
        );
        assert_eq!(added(["/EXTRA.dll", "/b.dll", "/c.dll"]), None);
        assert_eq!(added(["/extra.exe", "/b.dll", "/c.dll"]), None);
        assert!(added(["/Extra.More.dll", "/b.dll", "/c.dll"]).is_some());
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
