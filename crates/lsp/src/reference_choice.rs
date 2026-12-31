//! Which of a project's reference DLLs we use, where two of them share a name.
//!
//! The F# compiler reads one DLL of each simple name, and never sees a type that
//! only another DLL of that name declares. Which one it reads depends on the
//! order in which the build lists its references, on their paths, on F#'s own
//! list of the framework's DLLs and more. We predict none of that.
//!
//! But the .NET SDK settles most clashes before the compiler starts. Its
//! `ResolvePackageFileConflicts` task compares the packages' DLLs and the
//! framework's, and of those with one file name it keeps the one with the
//! highest assembly version; of those that tie, the one with the highest file
//! version; and of those that still tie, the framework's. So a clash is
//! **settled** if one of its DLLs wins against each of the others:
//!
//! - both come from a package or from the framework, they have the same file
//!   name, assembly name and public key token, and the task keeps the first; or
//! - they are copies of one file, so that it doesn't matter which is read, and
//!   the framework can't replace either.
//!
//! Then we use that one. Ties are common. `System.Text.Json` has assembly version
//! 8.0.0.0 in every release of .NET 8, and some packages come with copies of
//! other packages' DLLs.
//!
//! An exception to the task's rule is a framework's list of the packages it
//! replaces, whose DLLs lose to the framework's whatever their versions. A clash
//! that the list might decide against the highest version is not settled
//! ([`ReferenceOrigin::Package`]).
//!
//! In any other clash we use none of the DLLs, and the project's references have
//! to count as incomplete.
//!
//! `reference_choice_msbuild_diff` compares this with real builds.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::Path;

use borzoi_assembly::AssemblyIdentity;

/// Where a reference DLL comes from, as far as the SDK's rule depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReferenceOrigin {
    /// A NuGet package's compile asset.
    Package {
        /// The framework may say that it replaces this package. The framework's
        /// DLL then wins over a higher version.
        may_be_replaced: bool,
    },
    /// A framework's reference assembly.
    Framework,
    /// Anything that the SDK's rule doesn't cover: a project's output, or a DLL
    /// that we know nothing about.
    Elsewhere,
}

/// What becomes of a reference DLL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fate {
    /// We use it.
    Used,
    /// The build uses another DLL of its name. Or this is a second mention of
    /// the same file.
    Superseded,
    /// Another DLL has its name, and we can't tell which one the compiler reads.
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

/// The fate of each of `refs`, a project's references in any order. A DLL we
/// couldn't read is [`Fate::Used`]: whoever couldn't read it has to say so. It
/// still clashes with the others that have its file name.
pub(crate) fn choose(refs: &[Reference<'_>]) -> Vec<Fate> {
    let mut fates = vec![Fate::Used; refs.len()];
    // A file may be mentioned twice: a framework's folder can be a package that
    // the project also references. That's one DLL.
    let mut files: BTreeMap<&Path, (usize, Reference<'_>)> = BTreeMap::new();
    for (index, reference) in refs.iter().enumerate() {
        match files.entry(reference.0) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert((index, *reference));
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                fates[index] = Fate::Superseded;
                let origin = &mut entry.get_mut().1.1;
                *origin = of_one_file(*origin, reference.1);
            }
        }
    }
    let files: Vec<(usize, Reference<'_>)> = files.into_values().collect();
    for clash in clashes(&files) {
        let winner = settled(&clash);
        for (index, (_, _, manifest)) in clash {
            fates[index] = match winner {
                _ if manifest.is_none() => Fate::Used,
                Some(winner) if winner == index => Fate::Used,
                Some(_) => Fate::Superseded,
                None => Fate::Unsettled,
            };
        }
    }
    fates
}

fn of_one_file(a: ReferenceOrigin, b: ReferenceOrigin) -> ReferenceOrigin {
    use ReferenceOrigin::{Elsewhere, Framework, Package};
    match (a, b) {
        (Elsewhere, _) | (_, Elsewhere) => Elsewhere,
        (Framework, _) | (_, Framework) => Framework,
        (Package { may_be_replaced: a }, Package { may_be_replaced: b }) => Package {
            may_be_replaced: a || b,
        },
    }
}

/// The DLL that the SDK keeps of `clash`, by its index, if its rule settles the
/// clash.
fn settled(clash: &[(usize, Reference<'_>)]) -> Option<usize> {
    clash
        .iter()
        .find(|(index, dll)| {
            clash
                .iter()
                .all(|(other_index, other)| index == other_index || beats(dll, other))
        })
        .map(|(index, _)| *index)
}

/// Can we use the first of these two DLLs and not the second? Either the SDK's
/// rule keeps the first, or it doesn't matter.
fn beats(
    (path, origin, manifest): &Reference<'_>,
    (other_path, other_origin, other): &Reference<'_>,
) -> bool {
    let (Some(manifest), Some(other)) = (manifest, other) else {
        return false;
    };
    let copies = manifest.contents.is_some() && manifest.contents == other.contents;
    // If the framework replaces one of two packages, the task can drop the other's
    // copy along with it.
    let may_be_replaced = [origin, other_origin].into_iter().any(|origin| {
        matches!(
            origin,
            ReferenceOrigin::Package {
                may_be_replaced: true
            }
        )
    });
    if copies && (!may_be_replaced || *origin == ReferenceOrigin::Framework) {
        return true;
    }
    let named = |path: &Path, identity: &AssemblyIdentity| {
        let file_name = path.file_name().map(OsStr::to_owned);
        (file_name, identity.name.clone(), identity.public_key_token)
    };
    if named(path, manifest.identity) != named(other_path, other.identity) {
        return false;
    }
    let by_version = match manifest.identity.version.cmp(&other.identity.version) {
        Ordering::Equal => match (manifest.file_version, other.file_version) {
            (Some(file_version), Some(other)) => file_version.cmp(&other),
            (None, _) | (_, None) => return false,
        },
        decided => decided,
    };
    match (origin, other_origin) {
        (ReferenceOrigin::Elsewhere, _) | (_, ReferenceOrigin::Elsewhere) => false,
        (ReferenceOrigin::Package { may_be_replaced }, _) => {
            !may_be_replaced && by_version == Ordering::Greater
        }
        (ReferenceOrigin::Framework, ReferenceOrigin::Package { .. }) => {
            by_version != Ordering::Less
        }
        (ReferenceOrigin::Framework, ReferenceOrigin::Framework) => by_version == Ordering::Greater,
    }
}

/// The groups of two or more of `files` that share a file name or an assembly
/// name, directly or through others.
fn clashes<'a>(files: &[(usize, Reference<'a>)]) -> Vec<Vec<(usize, Reference<'a>)>> {
    let mut group_of: Vec<usize> = (0..files.len()).collect();
    let mut first_with: BTreeMap<(bool, String), usize> = BTreeMap::new();
    for (i, (_, (path, _, manifest))) in files.iter().enumerate() {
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
    let mut groups: BTreeMap<usize, Vec<(usize, Reference<'a>)>> = BTreeMap::new();
    for (file, group) in files.iter().zip(group_of) {
        groups.entry(group).or_default().push(*file);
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
