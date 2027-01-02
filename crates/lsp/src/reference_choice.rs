//! Which of a project's reference DLLs we use, where two of them share a name.
//!
//! The F# compiler reads one DLL of each simple name, and never sees a type that
//! only another DLL of that name declares. We don't predict which, but in two cases
//! we know enough:
//!
//! - **Copies of one file.** It doesn't matter which is read, so we use one. If some
//!   have an XML documentation file beside them, we use one that has, as it
//!   documents the others too. Two with different documentation aren't copies here.
//! - **A tie that the SDK breaks.** Two DLLs have one file name, assembly name, key
//!   and assembly version, and each comes from a restored package or from the
//!   targeting pack. `System.Text.Json` has assembly version 8.0.0.0 in every
//!   release of .NET 8, for example. The SDK's `ResolvePackageFileConflicts` task
//!   then keeps the one with the higher file version, or the pack's if those tie
//!   too, and the compiler gets no other. That holds only where nothing interferes
//!   with the SDK's build, which [`OutsideBuild`] says.
//!
//! Any other clash is left to the caller, which has a rule of its own for it, and one
//! that can choose wrongly (#1530).
//!
//! `reference_choice_msbuild_diff` compares this with real builds.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use borzoi_assembly::{AssemblyIdentity, Version};

use crate::paths::lexically_normalize;

/// Where a reference DLL comes from, as far as the SDK's rule depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReferenceOrigin {
    /// A NuGet package's compile asset.
    Package {
        /// The targeting pack may say that it replaces this package. Its DLL then
        /// wins over a higher version.
        may_be_replaced: bool,
    },
    /// A reference assembly of the targeting pack that the build uses. The SDK goes
    /// by the versions in the pack's own list (`FrameworkList.xml`), which aren't
    /// always the DLL's.
    TargetingPack {
        version: Version,
        file_version: Option<FileVersion>,
    },
    /// Any other, such as a project's output, one that we can't be sure of, or one with
    /// an extern alias, which the SDK's task leaves alone.
    Elsewhere,
}

/// What becomes of a reference DLL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fate {
    /// We use it.
    Used,
    /// We use another of its name.
    Superseded,
    /// Another DLL has its name, and we don't know which the compiler reads.
    Unsettled,
}

/// One reference DLL. The manifest is `None` if we couldn't read the DLL.
pub(crate) type Reference<'a> = (&'a Path, ReferenceOrigin, Option<Manifest<'a>>);

#[derive(Debug, Clone, Copy)]
pub(crate) struct Manifest<'a> {
    pub(crate) identity: &'a AssemblyIdentity,
    /// The DLL's `AssemblyFileVersionAttribute`, if it has one that is a plain
    /// version.
    pub(crate) file_version: Option<FileVersion>,
    /// A digest of the file, if we have one.
    pub(crate) contents: Option<u128>,
    /// The XML file beside it. It only matters, and is only known, where another
    /// DLL has the same contents.
    pub(crate) docs: Docs,
}

/// The XML documentation beside a DLL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Docs {
    Missing,
    /// Its digest.
    Present(u128),
    Unknown,
}

pub(crate) type FileVersion = [u16; 4];

/// The version in the text of an `AssemblyFileVersionAttribute`, if it's plain:
/// one to four decimal numbers.
pub(crate) fn file_version(text: &str) -> Option<FileVersion> {
    let mut version = [0; 4];
    for (i, part) in text.split('.').enumerate() {
        let plain = part.bytes().all(|b| b.is_ascii_digit());
        *version.get_mut(i)? = plain.then(|| part.parse().ok())??;
    }
    Some(version)
}

/// What we know of the files outside the SDK that the project's build reads. The
/// SDK settles a clash by its own rule only if none of them interferes.
///
/// We can't list every way to interfere, so this asks for the opposite: that we saw
/// every file, and that the project runs no build code of its own. Many packages
/// bring targets, mostly for their analyzers, and those are taken to leave the
/// references alone. A package that doesn't isn't noticed.
///
/// A project can steer the SDK without build code too, by what it sets. We notice
/// the names that [`steers_the_sdk`] knows, and don't claim to know them all: a
/// project that steers the SDK's conflict step, or the compiler's list of
/// references, in another way can get the wrong one of two DLLs that tie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutsideBuild {
    /// Whether a file or a property that we didn't see may take part.
    pub unseen: bool,
    /// The files with a target, a task registration or a choice of targets to run.
    pub with_code: BTreeSet<PathBuf>,
    /// Those that add a `Reference` item, which may be a further DLL of the name.
    pub with_references: BTreeSet<PathBuf>,
    /// Those that set something [that steers the SDK](steers_the_sdk).
    pub steering: BTreeSet<PathBuf>,
}

/// Whether a property, an item or an item definition called `name` is one by which a
/// project can change how the SDK settles a clash, such as
/// `PackageConflictOverrides`, or what the compiler gets, such as
/// `ReferencePathWithRefAssemblies`.
pub(crate) fn steers_the_sdk(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["packageconflict", "targetingpack", "referencepath"]
        .iter()
        .any(|word| name.contains(word))
}

/// Nothing is known.
impl Default for OutsideBuild {
    fn default() -> Self {
        OutsideBuild {
            unseen: true,
            with_code: BTreeSet::new(),
            with_references: BTreeSet::new(),
            steering: BTreeSet::new(),
        }
    }
}

impl OutsideBuild {
    /// Those of two evaluations that the build makes of one project.
    pub(crate) fn and(mut self, other: OutsideBuild) -> OutsideBuild {
        self.unseen |= other.unseen;
        self.with_code.extend(other.with_code);
        self.with_references.extend(other.with_references);
        self.steering.extend(other.steering);
        self
    }

    /// Whether the SDK's rule stands, where the restore put the packages in
    /// `package_folders`.
    pub(crate) fn leaves_the_sdks_rule(&self, package_folders: &[PathBuf]) -> bool {
        let is_packages = |file: &PathBuf| {
            let file = lexically_normalize(file);
            package_folders
                .iter()
                .any(|folder| file.starts_with(folder))
        };
        // `NETStandard.Library` is a package whose targets add its own DLLs.
        // `<folder>/netstandard.library/<version>/build/netstandard2.0/<this>`
        let is_netstandard = |file: &PathBuf| {
            let named = |part: Option<&OsStr>, name: &str| {
                part.is_some_and(|part| part.eq_ignore_ascii_case(name))
            };
            named(file.file_name(), "NETStandard.Library.targets")
                && named(
                    file.ancestors().nth(4).and_then(Path::file_name),
                    "NETStandard.Library",
                )
        };
        !self.unseen
            && self.with_code.iter().all(is_packages)
            && self.steering.iter().all(is_packages)
            && self.with_references.iter().all(is_netstandard)
    }
}

/// The fate of each of `refs`, a project's references in any order. A DLL we
/// couldn't read is [`Fate::Used`]: whoever couldn't read it has to say so. It
/// still clashes with the others that have its file name.
pub(crate) fn choose(refs: &[Reference<'_>]) -> Vec<Fate> {
    let mut fates = vec![Fate::Used; refs.len()];
    for clash in clashes(refs) {
        let winner = one_of_copies(refs, &clash).or_else(|| breaks_the_tie(refs, &clash));
        for index in clash {
            fates[index] = match winner {
                _ if refs[index].2.is_none() => Fate::Used,
                Some(winner) if winner == index => Fate::Used,
                Some(_) => Fate::Superseded,
                None => Fate::Unsettled,
            };
        }
    }
    fates
}

/// If all of `clash` are copies of one file, or that file itself, the one to use.
fn one_of_copies(refs: &[Reference<'_>], clash: &[usize]) -> Option<usize> {
    let (first, others) = clash.split_first()?;
    let is_first = |&other: &usize| refs[other].0 == refs[*first].0 && refs[other].2.is_some();
    if refs[*first].2.is_some() && others.iter().all(is_first) {
        return Some(*first);
    }
    let mut contents = BTreeSet::new();
    let mut documented = BTreeMap::new();
    for &index in clash {
        let manifest = refs[index].2?;
        contents.insert(manifest.contents?);
        match manifest.docs {
            Docs::Missing => {}
            Docs::Present(docs) => {
                documented.entry(docs).or_insert(index);
            }
            Docs::Unknown => return None,
        }
    }
    if contents.len() != 1 || documented.len() > 1 {
        return None;
    }
    Some(documented.into_values().next().unwrap_or(*first))
}

/// If `clash` is a tie of two, the one that the SDK's task keeps.
fn breaks_the_tie(refs: &[Reference<'_>], clash: &[usize]) -> Option<usize> {
    let &[a, b] = clash else {
        return None;
    };
    if keeps(&refs[a], &refs[b]) {
        Some(a)
    } else if keeps(&refs[b], &refs[a]) {
        Some(b)
    } else {
        None
    }
}

/// Whether the SDK's task keeps the first of two DLLs that tie, and drops the other.
fn keeps(
    (path, origin, manifest): &Reference<'_>,
    (other_path, other_origin, other): &Reference<'_>,
) -> bool {
    use ReferenceOrigin::{Elsewhere, Package, TargetingPack};
    let (Some(manifest), Some(other)) = (manifest, other) else {
        return false;
    };
    let named = |path: &Path, identity: &AssemblyIdentity| {
        let file_name = path.file_name().map(OsStr::to_owned);
        (file_name, identity.name.clone(), identity.public_key_token)
    };
    if named(path, manifest.identity) != named(other_path, other.identity) {
        return false;
    }
    let versions = |origin: &ReferenceOrigin, manifest: &Manifest<'_>| match *origin {
        TargetingPack {
            version,
            file_version,
        } => (version, file_version),
        Package { .. } | Elsewhere => (manifest.identity.version, manifest.file_version),
    };
    let (version, file_version) = versions(origin, manifest);
    let (other_version, other_file_version) = versions(other_origin, other);
    let (Some(file_version), Some(other_file_version)) = (file_version, other_file_version) else {
        return false;
    };
    if version != other_version {
        return false;
    }
    let by_file_version = file_version.cmp(&other_file_version);
    match (origin, other_origin) {
        (Package { may_be_replaced }, Package { .. } | TargetingPack { .. }) => {
            !may_be_replaced && by_file_version == Ordering::Greater
        }
        (TargetingPack { .. }, Package { .. }) => by_file_version != Ordering::Less,
        // Two packs rank by an order that we don't know.
        (TargetingPack { .. }, TargetingPack { .. }) => by_file_version == Ordering::Greater,
        (Elsewhere, _) | (_, Elsewhere) => false,
    }
}

/// The groups of two or more of `refs` that share a file name or an assembly
/// name, directly or through others, each in the order of `refs`.
fn clashes(refs: &[Reference<'_>]) -> Vec<Vec<usize>> {
    let mut group_of: Vec<usize> = (0..refs.len()).collect();
    let mut first_with: BTreeMap<(bool, String), usize> = BTreeMap::new();
    for (i, (path, _, manifest)) in refs.iter().enumerate() {
        let file_name = path.file_name().map(OsStr::to_string_lossy);
        let names = [
            file_name.map(|name| (true, any_case(&name))),
            manifest.map(|manifest| (false, any_case(&manifest.identity.name))),
        ];
        for name in names.into_iter().flatten() {
            let other = *first_with.entry(name).or_insert(i);
            let (from, to) = (group_of[i], group_of[other]);
            if from != to {
                for group in &mut group_of {
                    if *group == from {
                        *group = to;
                    }
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, group) in group_of.into_iter().enumerate() {
        groups.entry(group).or_default().push(i);
    }
    groups
        .into_values()
        .filter(|group| group.len() > 1)
        .collect()
}

/// `name` with its case taken away. Two names that any usual rule takes for one
/// have the same result, and so do some that .NET tells apart, such as `Straße`
/// and `Strasse`: MSBuild, NuGet, F# and the file system don't all have the same
/// rule, and it costs little to treat two names as one.
fn any_case(name: &str) -> String {
    let lower = |text: &str| -> String { text.chars().flat_map(char::to_lowercase).collect() };
    let upper = |text: &str| -> String { text.chars().flat_map(char::to_uppercase).collect() };
    // `ẞ` only becomes `ss` by way of `ß`, hence lower, upper and lower. The
    // dot above is what is left of a Turkish `İ` beside its `i`.
    lower(&upper(&lower(name))).replace('\u{307}', "")
}

#[cfg(test)]
mod tests;
