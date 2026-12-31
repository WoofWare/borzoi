//! Which of a project's reference DLLs the F# compiler reads, where two of
//! them share a name.
//!
//! The compiler reads one DLL of each simple name, and never sees a type that
//! only another DLL of that name declares. Two programs choose that DLL.
//!
//! **`fsc`** ([`compiler_reads`]) takes the first DLL of the name, whatever
//! the versions, signatures or contents. "First" is not quite the order of its
//! `-r:` options: it loads the framework's DLLs ahead of all the others
//! ([`load_ranks`]).
//!
//! **MSBuild** ([`build_reads`]) writes those `-r:` options, and most clashes
//! end there:
//!
//! 1. Of the package and framework DLLs that share a *file name*, the SDK
//!    keeps one (`ResolvePackageFileConflicts`): the highest assembly version,
//!    then the highest file version, then the framework's. A framework's own
//!    list of packages it replaces comes before all of that
//!    ([`AgainstFramework`]).
//! 2. Of the DLLs with one full identity, ignoring case,
//!    `ResolveAssemblyReference` keeps the last. Packages come after projects, in the order of their ids.
//! 3. It sorts what is left by file name and then by path, ignoring case. So
//!    of two projects that build `Shared.dll` at different versions, `fsc`
//!    reads the one whose path sorts first, however the project file lists
//!    them.
//!
//! So a clash between packages, or between a package and the framework, goes
//! to the highest version, while a clash with a project's output goes to the
//! first path. `same_name_unification_diff` holds the first half to F#, and
//! `reference_choice_msbuild_diff` holds the whole to real builds.
//!
//! Where we can't tell which DLL is read, the answer is [`Fate::Undecided`]:
//! none of the DLLs in the clash can be used, and the project's references
//! have to count as incomplete.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use borzoi_assembly::AssemblyIdentity;

/// Where a reference DLL comes from, as far as MSBuild's choice depends on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReferenceOrigin {
    /// A NuGet package's compile asset.
    Package {
        /// The package's id as its folder spells it, or `None` where the DLL
        /// isn't in a package folder we know.
        id: Option<String>,
        against_framework: AgainstFramework,
    },
    /// A framework's reference assembly.
    Framework,
    /// An F# project's output.
    FsharpProject {
        /// The DLL's path under each path by which the project files reach the
        /// project. MSBuild sorts by these, and doesn't follow links.
        spelt: Vec<PathBuf>,
        /// The same paths, for a build started from the entry project's real
        /// folder. They differ if a link leads to the workspace.
        spelt_from_real_folder: Vec<PathBuf>,
        in_build: InBuild,
    },
    /// The metadata we emitted for a C# project. Its path isn't the output's,
    /// so it can't be placed among the build's references.
    CsharpProject,
}

/// Whether the build references a project's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InBuild {
    Yes,
    /// Another project or package has its package id, so NuGet left it out.
    No,
    Unknown,
}

/// How a package's DLL fares against a framework DLL of the same file name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AgainstFramework {
    /// The framework lists this version of the package, or a later one, among
    /// those it replaces (`PackageOverrides.txt`): the framework's DLL wins.
    Yields,
    /// The higher version wins, and the framework wins a tie.
    ByVersion,
    /// The higher version wins, and we can't tell who wins a tie.
    ByVersionButNotTies,
    /// The framework's list couldn't be read, so the package's DLL loses if
    /// its version is lower, and otherwise we can't tell.
    Unclear,
}

/// What MSBuild's choice reads from a DLL's manifest.
#[derive(Debug, Clone)]
pub(crate) struct Manifest {
    pub(crate) identity: AssemblyIdentity,
    /// Empty for a neutral culture. `None` if we couldn't read it.
    pub(crate) culture: Option<String>,
    pub(crate) file_version: FileVersion,
}

/// A DLL's `AssemblyFileVersionAttribute`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub(crate) enum FileVersion {
    Is([u16; 4]),
    /// There is no such attribute. .NET then reports a version that depends
    /// on the operating system, so this equals only itself.
    Absent,
    /// The attribute isn't a plain dotted version, or we couldn't read it.
    #[default]
    Unclear,
}

impl FileVersion {
    /// The version in the attribute's text: one to four decimal numbers.
    pub(crate) fn parse(text: &str) -> FileVersion {
        let mut parts = [0u16; 4];
        for (i, piece) in text.split('.').enumerate() {
            let plain = !piece.is_empty() && piece.bytes().all(|b| b.is_ascii_digit());
            match (plain, parts.get_mut(i), piece.parse()) {
                (true, Some(part), Ok(number)) => *part = number,
                _ => return FileVersion::Unclear,
            }
        }
        FileVersion::Is(parts)
    }

    fn compare(self, other: FileVersion) -> Option<Ordering> {
        match (self, other) {
            (FileVersion::Is(a), FileVersion::Is(b)) => Some(a.cmp(&b)),
            (FileVersion::Absent, FileVersion::Absent) => Some(Ordering::Equal),
            _ => None,
        }
    }
}

/// What becomes of a reference DLL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fate {
    /// The compiler reads it.
    Read,
    /// The compiler reads another DLL in its place, or the build doesn't
    /// reference it at all.
    PassedOver,
    /// We can't tell whether the compiler reads it.
    Undecided,
}

/// The fate of each DLL of a build's references, given in any order. A DLL
/// whose manifest we couldn't read is `None`, and is left as it is
/// ([`Fate::Read`]): whoever couldn't read it has to say so.
pub(crate) fn build_reads(refs: &[(&Path, &ReferenceOrigin, Option<&Manifest>)]) -> Vec<Fate> {
    let mut fates = vec![Fate::Read; refs.len()];
    let mut known: Vec<Candidate<'_>> = Vec::new();
    let mut seen = HashSet::new();
    for (index, (path, origin, manifest)) in refs.iter().enumerate() {
        let Some(manifest) = manifest else { continue };
        // One file listed twice, as a framework pack is that the project also
        // references as a package, is one DLL.
        if !seen.insert(*path) {
            fates[index] = Fate::PassedOver;
            continue;
        }
        known.push(Candidate {
            index,
            path,
            origin,
            manifest,
        });
    }

    // A choice can only involve DLLs linked by a file name or a simple name,
    // so one we can't make spoils its own group and no other.
    let mut passed: Vec<Candidate<'_>> = Vec::new();
    for group in linked_groups(&known) {
        if let [alone] = group.as_slice() {
            passed.push(*alone);
            continue;
        }
        for candidate in &group {
            fates[candidate.index] = Fate::PassedOver;
        }
        match on_command_line(&group) {
            Some(kept) => passed.extend(kept),
            None => {
                for candidate in &group {
                    fates[candidate.index] = Fate::Undecided;
                }
            }
        }
    }

    // Groups share no file name, so sorting them together by file name alone
    // leaves each group in the order `on_command_line` gave it.
    passed.sort_by_key(|c| file_name(c.path).to_uppercase());
    let list: Vec<(&Path, &str)> = passed
        .iter()
        .map(|c| (c.path, c.manifest.identity.name.as_str()))
        .collect();
    for (candidate, fate) in passed.iter().zip(compiler_reads(&list)) {
        fates[candidate.index] = fate;
    }
    fates
}

#[derive(Debug, Clone, Copy)]
struct Candidate<'a> {
    index: usize,
    path: &'a Path,
    origin: &'a ReferenceOrigin,
    manifest: &'a Manifest,
}

impl Candidate<'_> {
    fn is_project(&self) -> bool {
        match self.origin {
            ReferenceOrigin::Package { .. } | ReferenceOrigin::Framework => false,
            ReferenceOrigin::FsharpProject { .. } | ReferenceOrigin::CsharpProject => true,
        }
    }
}

/// `candidates` split into the groups that a shared file name or a shared
/// simple name links, ignoring case.
fn linked_groups<'a>(candidates: &[Candidate<'a>]) -> Vec<Vec<Candidate<'a>>> {
    let mut group_of: Vec<usize> = (0..candidates.len()).collect();
    let mut first_with: BTreeMap<(bool, String), usize> = BTreeMap::new();
    for (i, candidate) in candidates.iter().enumerate() {
        let names = [
            (false, file_name(candidate.path).to_uppercase()),
            (true, candidate.manifest.identity.name.to_uppercase()),
        ];
        for name in names {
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
    let mut groups: BTreeMap<usize, Vec<Candidate<'a>>> = BTreeMap::new();
    for (candidate, group) in candidates.iter().zip(group_of) {
        groups.entry(group).or_default().push(*candidate);
    }
    groups.into_values().collect()
}

/// The DLLs of one linked group that MSBuild passes to the compiler, in the
/// order it passes them, or `None` if we can't tell.
fn on_command_line<'a>(group: &[Candidate<'a>]) -> Option<Vec<Candidate<'a>>> {
    let mut projects = Vec::new();
    let mut kept = Vec::new();
    for dll in group {
        match dll.origin {
            ReferenceOrigin::Package { .. } | ReferenceOrigin::Framework => kept.push(*dll),
            ReferenceOrigin::FsharpProject { in_build, .. } => match in_build {
                InBuild::Yes => projects.push(*dll),
                InBuild::No => {}
                InBuild::Unknown => return None,
            },
            ReferenceOrigin::CsharpProject => return None,
        }
    }
    if projects.is_empty() && kept.is_empty() {
        return None;
    }
    kept = without_file_conflicts(&kept)?;
    kept.extend(projects);
    kept = without_equal_identities(&kept)?;
    sorted_as_msbuild_does(kept)
}

/// The package and framework DLLs that `ResolvePackageFileConflicts` keeps: of
/// those with one file name, the ones that no other beats.
fn without_file_conflicts<'a>(dlls: &[Candidate<'a>]) -> Option<Vec<Candidate<'a>>> {
    // The task tells `shared.dll` from `Shared.dll`, though the next steps
    // don't.
    let mut by_file: BTreeMap<_, Vec<Candidate<'a>>> = BTreeMap::new();
    for dll in dlls {
        by_file.entry(file_name(dll.path)).or_default().push(*dll);
    }
    let mut kept = Vec::new();
    for rivals in by_file.into_values() {
        // The task compares two at a time, in the order it meets them. The
        // order doesn't matter if the DLLs that no other beats all beat every
        // DLL that some other does.
        let mut unbeaten = Vec::new();
        let mut beaten = Vec::new();
        for (i, dll) in rivals.iter().enumerate() {
            let mut loses = false;
            for (j, rival) in rivals.iter().enumerate() {
                if i != j {
                    loses |= in_file_conflict(dll, rival)? == Ordering::Less;
                }
            }
            if loses {
                beaten.push(*dll);
            } else {
                unbeaten.push(*dll);
            }
        }
        for winner in &unbeaten {
            for loser in &beaten {
                if in_file_conflict(winner, loser)? != Ordering::Greater {
                    return None;
                }
            }
        }
        if unbeaten.is_empty() {
            return None;
        }
        kept.extend(unbeaten);
    }
    Some(kept)
}

/// How `a` fares against `b` in `ResolvePackageFileConflicts`: `Greater` if it
/// wins, and `Equal` if the task keeps both.
fn in_file_conflict(a: &Candidate<'_>, b: &Candidate<'_>) -> Option<Ordering> {
    let against_framework = |c: &Candidate<'_>| match c.origin {
        ReferenceOrigin::Package {
            against_framework, ..
        } => Some(*against_framework),
        _ => None,
    };
    match (against_framework(a), against_framework(b)) {
        (Some(_), Some(_)) | (None, None) => by_versions(a, b),
        (Some(package), None) => package_against_framework(package, a, b),
        (None, Some(package)) => package_against_framework(package, b, a).map(Ordering::reverse),
    }
}

fn package_against_framework(
    rule: AgainstFramework,
    package: &Candidate<'_>,
    framework: &Candidate<'_>,
) -> Option<Ordering> {
    match rule {
        AgainstFramework::Yields => Some(Ordering::Less),
        AgainstFramework::ByVersion => match by_versions(package, framework)? {
            Ordering::Equal => Some(Ordering::Less),
            decided => Some(decided),
        },
        AgainstFramework::ByVersionButNotTies => match by_versions(package, framework)? {
            Ordering::Equal => None,
            decided => Some(decided),
        },
        AgainstFramework::Unclear => match by_versions(package, framework)? {
            Ordering::Less => Some(Ordering::Less),
            Ordering::Equal | Ordering::Greater => None,
        },
    }
}

fn by_versions(a: &Candidate<'_>, b: &Candidate<'_>) -> Option<Ordering> {
    match a
        .manifest
        .identity
        .version
        .cmp(&b.manifest.identity.version)
    {
        Ordering::Equal => a.manifest.file_version.compare(b.manifest.file_version),
        decided => Some(decided),
    }
}

/// `dlls` with one DLL of each full identity: `ResolveAssemblyReference` keeps
/// the last it meets.
fn without_equal_identities<'a>(dlls: &[Candidate<'a>]) -> Option<Vec<Candidate<'a>>> {
    type Identity<'a> = (String, borzoi_assembly::Version, Option<[u8; 8]>);
    let mut by_identity: BTreeMap<Identity<'_>, Vec<Candidate<'a>>> = BTreeMap::new();
    for dll in dlls {
        let identity = &dll.manifest.identity;
        by_identity
            .entry((
                identity.name.to_uppercase(),
                identity.version,
                identity.public_key_token,
            ))
            .or_default()
            .push(*dll);
    }
    let mut kept = Vec::new();
    for same in by_identity.into_values() {
        let mut by_culture: BTreeMap<String, Vec<Candidate<'a>>> = BTreeMap::new();
        if let [alone] = same.as_slice() {
            kept.push(*alone);
            continue;
        }
        for dll in same {
            let culture = dll.manifest.culture.as_ref()?.to_uppercase();
            by_culture.entry(culture).or_default().push(dll);
        }
        for equal in by_culture.into_values() {
            kept.push(last_met(&equal)?);
        }
    }
    Some(kept)
}

/// The one of `equal`, DLLs of one identity, that `ResolveAssemblyReference`
/// meets last: packages come after projects, in the order of their ids.
fn last_met<'a>(equal: &[Candidate<'a>]) -> Option<Candidate<'a>> {
    let packages: Vec<Candidate<'a>> = equal.iter().filter(|c| !c.is_project()).copied().collect();
    let last = match (packages.as_slice(), equal) {
        ([alone], _) | ([], [alone]) => return Some(*alone),
        // Projects come in the order the project lists them and then in
        // NuGet's order for the others, which we don't know.
        ([], _) => return None,
        ([first, rest @ ..], _) => {
            let mut last = *first;
            for dll in rest {
                match ignoring_case(package_id(&last)?, package_id(dll)?)? {
                    Ordering::Less => last = *dll,
                    Ordering::Greater => {}
                    Ordering::Equal => return None,
                }
            }
            last
        }
    };
    Some(last)
}

fn package_id<'a>(dll: &Candidate<'a>) -> Option<&'a str> {
    match dll.origin {
        ReferenceOrigin::Package { id, .. } => id.as_deref(),
        _ => None,
    }
}

/// `dlls` in the order `ResolveAssemblyReference` returns them: by file name
/// and then by path, ignoring case. `None` if it depends on how the build spells
/// a project's path.
fn sorted_as_msbuild_does(dlls: Vec<Candidate<'_>>) -> Option<Vec<Candidate<'_>>> {
    let mut sorted: Vec<Candidate<'_>> = Vec::with_capacity(dlls.len());
    for dll in dlls {
        let mut at = sorted.len();
        for (i, other) in sorted.iter().enumerate() {
            if in_msbuild_order(&dll, other)? == Ordering::Less {
                at = at.min(i);
            }
        }
        sorted.insert(at, dll);
    }
    Some(sorted)
}

fn in_msbuild_order(a: &Candidate<'_>, b: &Candidate<'_>) -> Option<Ordering> {
    fn spellings<'c>(c: &'c Candidate<'_>, from_real_folder: bool) -> Vec<&'c Path> {
        match c.origin {
            ReferenceOrigin::FsharpProject {
                spelt,
                spelt_from_real_folder,
                ..
            } => {
                let paths = if from_real_folder {
                    spelt_from_real_folder
                } else {
                    spelt
                };
                paths.iter().map(PathBuf::as_path).collect()
            }
            _ => vec![c.path],
        }
    }
    match ignoring_case(&file_name(a.path), &file_name(b.path))? {
        Ordering::Equal => {}
        decided => return Some(decided),
    }
    let mut order = None;
    for from_real_folder in [false, true] {
        for a in spellings(a, from_real_folder) {
            for b in spellings(b, from_real_folder) {
                let this = ignoring_case(a.to_str()?, b.to_str()?)?;
                if this == Ordering::Equal || order.is_some_and(|order| order != this) {
                    return None;
                }
                order = Some(this);
            }
        }
    }
    order
}

/// The order .NET's `OrdinalIgnoreCase` gives `a` and `b`. `None` if it turns
/// on a letter outside ASCII.
fn ignoring_case(a: &str, b: &str) -> Option<Ordering> {
    let (mut a, mut b) = (a.chars(), b.chars());
    loop {
        match (a.next(), b.next()) {
            (None, None) => return Some(Ordering::Equal),
            (None, Some(_)) => return Some(Ordering::Less),
            (Some(_), None) => return Some(Ordering::Greater),
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) if x.is_ascii() && y.is_ascii() => {
                match x.to_ascii_uppercase().cmp(&y.to_ascii_uppercase()) {
                    Ordering::Equal => {}
                    decided => return Some(decided),
                }
            }
            _ => return None,
        }
    }
}

/// The fate of each DLL of `list`, the DLLs `fsc` is given in the order it is
/// given them, each with its simple name: it reads the first it loads of each
/// name.
pub(crate) fn compiler_reads(list: &[(&Path, &str)]) -> Vec<Fate> {
    let mut by_name: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, (_, name)) in list.iter().enumerate() {
        by_name.entry(name).or_default().push(i);
    }
    let mut fates = vec![Fate::Read; list.len()];
    if by_name.values().all(|same| same.len() == 1) {
        return fates;
    }
    let paths: Vec<&Path> = list.iter().map(|(path, _)| *path).collect();
    let ranks = load_ranks(&paths);
    for same in by_name.into_values().filter(|same| same.len() > 1) {
        let mut firsts = ranks
            .iter()
            .map(|ranks| same.iter().copied().min_by_key(|&i| (ranks[i], i)));
        let first = firsts.next().flatten();
        let agreed = firsts.all(|other| other == first);
        for i in same {
            fates[i] = match agreed {
                false => Fate::Undecided,
                true if Some(i) == first => Fate::Read,
                true => Fate::PassedOver,
            };
        }
    }
    fates
}

/// The order in which `fsc` loads its references: for each DLL a rank, those
/// of one rank being loaded in the order they're listed. First the core
/// library, then `FSharp.Core`, then every DLL it takes for the framework's,
/// and then the rest (`TcImports.BuildFrameworkTcImports` and
/// `TcConfig.IsSystemAssembly`).
///
/// It takes a DLL for the framework's if its file name is on a fixed list, or
/// its folder's path contains `Microsoft.NETCore.App.Ref`, or its folder is
/// the core library's. Which DLL is the core library depends on the target
/// framework, so there is one ranking for each DLL here that could be it.
fn load_ranks(paths: &[&Path]) -> Vec<Vec<u8>> {
    let first_named = |wanted: &str| {
        paths
            .iter()
            .position(|path| stem(path).eq_ignore_ascii_case(wanted))
    };
    let fsharp_core = first_named("FSharp.Core");
    let mut cores: Vec<Option<usize>> = ["System.Runtime", "netstandard", "mscorlib"]
        .into_iter()
        .filter_map(|name| first_named(name).map(Some))
        .collect();
    if cores.is_empty() {
        cores.push(None);
    }
    cores
        .into_iter()
        .map(|core| {
            let core_folder = core.and_then(|core| paths[core].parent());
            paths
                .iter()
                .enumerate()
                .map(|(i, path)| {
                    let folder = path.parent();
                    let framework = system_assemblies().contains(&&*stem(path))
                        || folder.is_some_and(|f| {
                            f.to_string_lossy().contains("Microsoft.NETCore.App.Ref")
                        })
                        || (core_folder.is_some() && folder == core_folder);
                    if Some(i) == core && framework {
                        0
                    } else if Some(i) == fsharp_core {
                        1
                    } else if framework {
                        2
                    } else {
                        3
                    }
                })
                .collect()
        })
        .collect()
}

/// The file names that `fsc` takes for the framework's wherever they lie
/// (`FxResolver.GetSystemAssemblies`).
fn system_assemblies() -> &'static [&'static str] {
    static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        include_str!("reference_choice/system_assemblies.txt")
            .lines()
            .collect()
    })
}

fn file_name(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name().unwrap_or_default().to_string_lossy()
}

fn stem(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_stem().unwrap_or_default().to_string_lossy()
}

#[cfg(test)]
mod tests;
