//! Which DLLs a project's `<Reference>` items give the compiler.
//!
//! An item can add a DLL to the compiler's references, take one away, or do
//! nothing: that depends on what else the build has, and on what else the
//! project does. So [`judge`] answers for one plain shape, which
//! `reference_items_msbuild_diff` holds to real builds. For anything else it
//! says that the references aren't fully known.
//!
//! The plain shape is a project where only the SDK decides what a build makes
//! of the items ([`borzoi_msbuild::ParsedProject::assembly_references`]), and
//! each item is one of these:
//!
//! - a plain name with a `HintPath` to a DLL of that assembly;
//! - the plain name, and nothing else, of an assembly that's there without it;
//! - one that `NETStandard.Library` writes, for a file of its own.

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use borzoi_assembly::{Ecma335Assembly, EcmaView};
use borzoi_msbuild::observed::{self, Observer};
use borzoi_msbuild::{AssemblyReference, AssemblyReferences, AssemblyReferencesUnknown};
use borzoi_nuget::NuGetFramework;
use borzoi_verdict::Verdict;

use crate::paths::{lexically_normalize, paths_equal};

/// Whether an item with a hint may have this metadatum. Only `HintPath` has a
/// say in which file the compiler gets.
fn goes_with_a_hint((name, value): (&String, &String)) -> bool {
    match name.as_str() {
        "hintpath" | "private" | "visible" | "pack" => true,
        // This is how a build treats a plain name in any case.
        "specificversion" => value.eq_ignore_ascii_case("false"),
        _ => false,
    }
}

/// The metadata that `NETStandard.Library` gives the items for its own files.
const NETSTANDARD_METADATA: [&str; 5] = [
    "facade",
    "private",
    "visible",
    "nugetpackageid",
    "nugetpackageversion",
];

const CLASH: &str = "a <Reference> has the name of another reference";

/// What the items of one project come to.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Judged {
    /// The DLLs they add to the references that the project has without them.
    pub dlls: Vec<PathBuf>,
    /// Why the references aren't fully known, once for each reason.
    pub doubts: Vec<&'static str>,
}

/// The references that the project has without its `<Reference>` items.
pub(crate) struct Others<'a> {
    /// The DLLs of packages and of the framework.
    pub libraries: &'a [PathBuf],
    /// The DLLs that the projects it references build.
    pub projects: &'a [PathBuf],
}

impl Others<'_> {
    /// The names of all of them: of each file, and of the assembly in it. `None`
    /// if one can't be read.
    fn names(&self, observer: &Observer) -> Option<HashSet<String>> {
        let mut names = HashSet::new();
        for dll in self.libraries.iter().chain(self.projects) {
            names.extend(stem(dll));
            names.insert(assembly_name(dll, observer)?);
        }
        Some(names)
    }
}

/// What one item comes to.
enum Item {
    /// The build has this file without the item.
    Known,
    /// The compiler gets this DLL because of the item.
    Adds(PathBuf),
    Doubt(&'static str),
}

/// Work out what `references`, the items of the project in `project_dir`,
/// change about the compiler's references. `framework` is the framework that
/// the project is served for, if it has one.
pub(crate) fn judge(
    references: &Verdict<AssemblyReferences, AssemblyReferencesUnknown>,
    others: &Others<'_>,
    project_dir: &Path,
    framework: Option<&str>,
    observer: &Observer,
) -> Judged {
    let references = match references {
        Verdict::Certain(references) => references,
        Verdict::Unknown(why) => {
            return Judged {
                dlls: Vec::new(),
                doubts: vec![match why {
                    AssemblyReferencesUnknown::List => {
                        "the project's <Reference> items could not be established"
                    }
                    AssemblyReferencesUnknown::ChangedBy(name) => {
                        tracing::info!(
                            project_dir = %project_dir.display(),
                            name,
                            "the project has a say in how a build makes its references"
                        );
                        "the project has a say in how a build makes its references"
                    }
                }],
            };
        }
    };
    let modern = framework.is_some_and(is_modern);
    let mut judged = Judged::default();
    // Each DLL to add, by the name that a build tells two of them apart by.
    let mut added: BTreeMap<String, PathBuf> = BTreeMap::new();
    let taken = OnceCell::new();
    for item in &references.items {
        let doubt = match judge_item(item, references, others, project_dir, modern, observer) {
            Item::Known => continue,
            Item::Doubt(why) => why,
            Item::Adds(dll) => {
                let name = stem(&dll).unwrap_or_default();
                let clashes = taken
                    .get_or_init(|| others.names(observer))
                    .as_ref()
                    .is_none_or(|taken: &HashSet<String>| taken.contains(&name));
                match added.get(&name) {
                    _ if clashes => CLASH,
                    Some(other) if !paths_equal(other, &dll) => {
                        "two <Reference> items name different files of one name"
                    }
                    _ => {
                        added.insert(name, dll);
                        continue;
                    }
                }
            }
        };
        tracing::info!(
            item = %item.identity,
            project_dir = %project_dir.display(),
            why = doubt,
            "a <Reference> item that borzoi can't resolve"
        );
        if !judged.doubts.contains(&doubt) {
            judged.doubts.push(doubt);
        }
    }
    judged.dlls = added.into_values().collect();
    judged
}

fn judge_item(
    item: &AssemblyReference,
    references: &AssemblyReferences,
    others: &Others<'_>,
    project_dir: &Path,
    modern: bool,
    observer: &Observer,
) -> Item {
    if !item.metadata_certain {
        return Item::Doubt("a <Reference> has metadata that borzoi can't work out");
    }
    let named = lexically_normalize(&project_dir.join(&item.identity));
    let of_netstandard = item
        .metadata
        .keys()
        .all(|name| NETSTANDARD_METADATA.contains(&name.as_str()));
    // The assets file has given us these.
    if of_netstandard && others.libraries.iter().any(|dll| paths_equal(dll, &named)) {
        return Item::Known;
    }
    if !modern {
        return Item::Doubt("borzoi doesn't resolve a <Reference> for this target framework");
    }
    if !is_simple_name(&item.identity) {
        return Item::Doubt("a <Reference> isn't named after an assembly alone");
    }
    let name = item.identity.to_lowercase();
    if !references.candidate_files.as_ref().is_some_and(|files| {
        files
            .iter()
            .filter(|file| has_assembly_extension(file))
            .all(|file| stem(Path::new(file)).as_ref() != Some(&name))
    }) {
        return Item::Doubt("a file among the project's items may stand for a <Reference>");
    }
    let is_library = others
        .libraries
        .iter()
        .any(|dll| stem(dll).as_ref() == Some(&name));
    if item.metadata.is_empty() {
        // A build takes a file of just this name too.
        return if is_library && !observed::is_file(observer, &named) {
            Item::Known
        } else {
            Item::Doubt("a <Reference> names an assembly that borzoi can't find")
        };
    }
    let Some(hint) = item
        .metadata
        .get("hintpath")
        .filter(|hint| is_dll_path(hint))
        .filter(|_| item.metadata.iter().all(goes_with_a_hint))
    else {
        return Item::Doubt("a <Reference> has metadata that borzoi doesn't model");
    };
    if is_library {
        // The SDK puts a package's own file in place of an item of its name,
        // whatever the item's hint is.
        return Item::Doubt(CLASH);
    }
    dll_at(hint, project_dir, observer)
}

/// Put `dlls` in the order that the compiler reads them in, which decides what
/// a name means where two of them open a module of their own. The framework's
/// and FSharp.Core come first (`TcAssemblyResolutions.SplitNonFoundationalResolutions`).
/// The rest are in the order of the build's list, which
/// `ResolveAssemblyReference` sorts by file name, ignoring case.
pub(crate) fn in_build_order(dlls: &mut [PathBuf], framework: &HashSet<PathBuf>) {
    dlls.sort_by_cached_key(|dll| {
        let first = framework.contains(dll) || stem(dll).as_deref() == Some("fsharp.core");
        let name = dll.file_name().unwrap_or_default().to_string_lossy();
        // .NET compares the UTF-16 units of the names in upper case.
        let name: Vec<u16> = name.to_uppercase().encode_utf16().collect();
        (!first, name)
    });
}

/// The DLL that `text`, a path in the project, names, where it's an assembly
/// of the name that its file has. A build tells references apart by file name
/// in one place and by assembly name in another, so we answer only where the
/// two agree.
fn dll_at(text: &str, project_dir: &Path, observer: &Observer) -> Item {
    let dll = lexically_normalize(&project_dir.join(text));
    // The build starts from the folder that a link to the project's folder
    // leads to, so `..` can leave it for another place than it does here.
    let real = |path: &Path| observed::canonicalize(observer, path).ok();
    let built = real(project_dir).and_then(|dir| real(&lexically_normalize(&dir.join(text))));
    if built.is_none() || built != real(&dll) || !observed::is_file(observer, &dll) {
        return Item::Doubt("a <Reference> has a path with no DLL there");
    }
    match assembly_name(&dll, observer) {
        Some(name) if Some(&name) == stem(&dll).as_ref() => Item::Adds(dll),
        _ => Item::Doubt("a <Reference> names a file that isn't an assembly of that name"),
    }
}

/// The name of the assembly in the file at `dll`, in lower case.
fn assembly_name(dll: &Path, observer: &Observer) -> Option<String> {
    let bytes = observed::read_stamped(observer, dll).ok()?;
    let assembly = Ecma335Assembly::parse(&bytes).ok()?;
    Some(assembly.identity().name.to_lowercase())
}

/// Whether `text` is a DLL's path as it stands. MSBuild finds nothing at one
/// with blanks around it, and may decode a `%20` in one a second time.
fn is_dll_path(text: &str) -> bool {
    text.trim() == text && !text.contains('%') && text.to_ascii_lowercase().ends_with(".dll")
}

/// Whether `name` is an assembly's name alone: no version, no path, and no
/// extension that a build would take off.
fn is_simple_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !has_assembly_extension(name)
}

/// Whether `name` ends as the files do that a build takes for assemblies.
fn has_assembly_extension(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".dll", ".exe", ".winmd"]
        .iter()
        .any(|extension| name.ends_with(extension))
}

/// `path`'s file name without its extension, in lower case.
fn stem(path: &Path) -> Option<String> {
    Some(path.file_stem()?.to_str()?.to_lowercase())
}

/// Whether `moniker` is a framework of .NET Core's line or .NET Standard. A
/// build for .NET Framework looks in more places, and adds references of its
/// own, and so does one for a platform (`net8.0-windows`).
fn is_modern(moniker: &str) -> bool {
    NuGetFramework::parse(moniker).is_ok_and(|framework| {
        framework.platform().is_none()
            && [".NETCoreApp", ".NETStandard"]
                .iter()
                .any(|modern| framework.framework().eq_ignore_ascii_case(modern))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observed::Unobserved;

    fn judged(
        references: &Verdict<AssemblyReferences, AssemblyReferencesUnknown>,
        framework: Option<&str>,
    ) -> Judged {
        judge(
            references,
            &Others {
                libraries: &[PathBuf::from("/packs/System.Xml.dll")],
                projects: &[],
            },
            Path::new("/project"),
            framework,
            &Unobserved::Harness.msbuild_observer(),
        )
    }

    /// `reference_items_msbuild_diff` can't build for .NET Framework, or for no
    /// framework, so this holds that a bare name of the framework's, which it
    /// shows is answered elsewhere, isn't there.
    #[test]
    fn only_modern_frameworks_are_answered_for() {
        let references = Verdict::Certain(AssemblyReferences {
            items: vec![AssemblyReference {
                identity: "System.Xml".to_owned(),
                metadata: BTreeMap::new(),
                metadata_certain: true,
            }],
            candidate_files: Some(Vec::new()),
        });
        for (framework, answered) in [
            (Some("net10.0"), true),
            (Some("net8.0-windows7.0"), false),
            (Some("netcoreapp3.1"), true),
            (Some("netstandard2.0"), true),
            (Some("net472"), false),
            (Some("net48"), false),
            (Some("something"), false),
            (None, false),
        ] {
            let judged = judged(&references, framework);
            assert_eq!(
                judged.doubts.is_empty(),
                answered,
                "{framework:?}: {judged:?}"
            );
        }
    }

    #[test]
    fn an_unknown_list_is_a_doubt() {
        for why in [
            AssemblyReferencesUnknown::List,
            AssemblyReferencesUnknown::ChangedBy("ReferencePath"),
        ] {
            assert_eq!(
                judged(&Verdict::Unknown(why), Some("net10.0")).doubts.len(),
                1
            );
        }
    }
}
