//! Temporary directories for test trees, refused where a tool's upward search
//! would read a file above them.
//!
//! .NET's SDK selection, MSBuild's `Directory.Build.*` imports and response
//! files, and NuGet's central package management and settings each search
//! upward from a project for a file of a fixed name and read what they find.
//! A tree a test makes in the shared temporary directory therefore reads
//! whatever another process left above it: a `global.json` or
//! `Directory.Build.props` in `/tmp` changed the answers of 273 tests across
//! `borzoi`, `borzoi-msbuild` and `borzoi-nuget` (#1193). Some of those
//! searches are made by the real `dotnet` processes the tests start, which no
//! bound in our code can stop, so the tree's surroundings must be clean.
//!
//! Every function here makes a directory as its `tempfile` namesake does, then
//! panics, naming the file, if a directory above it holds an entry of one of
//! [`SEARCHED_NAMES`]. That environment is hostile to the harness, and a loud
//! refusal is the answer the repository's `AGENTS.md` asks of a tool in one.
//! Each crate whose tests make trees bans, in its `clippy.toml`, the two
//! routes into the temporary directory: `tempfile`'s directory constructors
//! and `std::env::temp_dir`, from which a root could be built by hand. A root
//! built from another directory (`CARGO_TARGET_TMPDIR`, a literal path) is
//! made with [`new_in`] or [`from_builder_in`] and is checked, but nothing
//! makes a test take that route: clippy cannot tell `env!("CARGO_TARGET_TMPDIR")`
//! from the `env!` reads every crate needs, and such a root is outside this
//! module's claim (#1442).
//!
//! The claim is the names in [`SEARCHED_NAMES`], no more. Four of them each
//! changed test answers when planted in `TMPDIR` (#1193): `global.json`,
//! `Directory.Build.props`, `Directory.Build.targets` and
//! `Directory.Packages.props`. The others are read by searches the tests'
//! tools make, but no test was shown to depend on them, so refusing them may
//! refuse more than it must. Whether the list holds every name a test's answer
//! depends on is not claimed: the decoys tried only names already suspected,
//! and #1441 is the generator that would find the rest.

use std::io;
use std::path::{Path, PathBuf};

use tempfile::{Builder, TempDir};

/// The file names an upward search from a project reads, each with the
/// search that reads it. Any entry of the name counts, whatever its kind: the
/// searches differ over whether a directory or a dangling link of the name
/// stops them, and refusing every kind needs no answer to that.
pub const SEARCHED_NAMES: &[(&str, &str)] = &[
    ("global.json", "the .NET host's SDK selection"),
    ("Directory.Build.props", "MSBuild's Microsoft.Common.props"),
    (
        "Directory.Build.targets",
        "MSBuild's Microsoft.Common.targets",
    ),
    ("Directory.Build.rsp", "MSBuild's response-file search"),
    (
        "Directory.Packages.props",
        "NuGet's central package management",
    ),
    ("nuget.config", "NuGet's settings search"),
    ("NuGet.config", "NuGet's settings search"),
    ("NuGet.Config", "NuGet's settings search"),
];

/// [`tempfile::tempdir`], refused where a search would read above it.
pub fn new() -> io::Result<TempDir> {
    #[allow(
        clippy::disallowed_methods,
        reason = "this module is the checked wrapper"
    )]
    checked(tempfile::tempdir())
}

/// [`tempfile::tempdir_in`], refused where a search would read above it.
pub fn new_in(dir: impl AsRef<Path>) -> io::Result<TempDir> {
    #[allow(
        clippy::disallowed_methods,
        reason = "this module is the checked wrapper"
    )]
    checked(tempfile::tempdir_in(dir))
}

/// [`Builder::tempdir`], refused where a search would read above it.
pub fn from_builder(builder: &Builder<'_, '_>) -> io::Result<TempDir> {
    #[allow(
        clippy::disallowed_methods,
        reason = "this module is the checked wrapper"
    )]
    checked(builder.tempdir())
}

/// [`Builder::tempdir_in`], refused where a search would read above it.
pub fn from_builder_in(builder: &Builder<'_, '_>, dir: impl AsRef<Path>) -> io::Result<TempDir> {
    #[allow(
        clippy::disallowed_methods,
        reason = "this module is the checked wrapper"
    )]
    checked(builder.tempdir_in(dir))
}

fn checked(made: io::Result<TempDir>) -> io::Result<TempDir> {
    let dir = made?;
    if let Some((entry, reader)) = searched_entry_above(dir.path()) {
        let names: Vec<&str> = SEARCHED_NAMES.iter().map(|(name, _)| *name).collect();
        panic!(
            "refusing to make a test tree at {}: {} is above it, and {reader} reads such an \
             entry above a project, so the test's answer would depend on it. \
             Set TMPDIR to a directory with none of {} above it (#1193).",
            dir.path().display(),
            entry.display(),
            names.join(", "),
        );
    }
    Ok(dir)
}

/// The first entry of a [`SEARCHED_NAMES`] name in a directory strictly above
/// `dir`, with the search that reads it. The directories above are taken both
/// as `dir` is spelt and as it resolves: our own walks follow the spelling,
/// and the .NET host walks the physical path. A relative spelling is not
/// walked, since its last ancestor is the empty path, which names the working
/// directory; its resolved path holds every directory above it. `dir`
/// exists, as a directory a constructor has just made does.
pub fn searched_entry_above(dir: &Path) -> Option<(PathBuf, &'static str)> {
    let resolved = std::fs::canonicalize(dir).ok();
    [dir.is_absolute().then_some(dir), resolved.as_deref()]
        .into_iter()
        .flatten()
        .flat_map(|spelling| spelling.ancestors().skip(1))
        .find_map(|above| {
            SEARCHED_NAMES.iter().find_map(|&(name, reader)| {
                let entry = above.join(name);
                std::fs::symlink_metadata(&entry)
                    .is_ok()
                    .then_some((entry, reader))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panic_silence::catch_unwind_silent;
    use std::fs;

    /// A root for a fixture, made without the check under test: the fixture
    /// plants the very entries the check refuses.
    fn unchecked_root() -> TempDir {
        #[allow(
            clippy::disallowed_methods,
            reason = "the fixture plants the entries the check refuses"
        )]
        tempfile::tempdir().expect("a fixture root")
    }

    #[derive(Clone, Copy, Debug)]
    enum Entry {
        File,
        Directory,
        #[cfg(unix)]
        DanglingLink,
    }

    const ENTRIES: &[Entry] = &[
        Entry::File,
        Entry::Directory,
        #[cfg(unix)]
        Entry::DanglingLink,
    ];

    fn plant(at: &Path, entry: Entry) {
        match entry {
            Entry::File => fs::write(at, "{}").unwrap(),
            Entry::Directory => fs::create_dir(at).unwrap(),
            #[cfg(unix)]
            Entry::DanglingLink => std::os::unix::fs::symlink("absent", at).unwrap(),
        }
    }

    /// How the test reaches the directory it asks for, and where the entry
    /// is planted: above the directory's own path; or above the path a link
    /// resolves to, the link's own spelling holding nothing; or above the
    /// link's spelling, where the path it resolves to holds nothing.
    #[derive(Clone, Copy, Debug)]
    enum Reach {
        Direct,
        #[cfg(unix)]
        LinkToPlanted,
        #[cfg(unix)]
        LinkUnderPlanted,
    }

    const REACHES: &[Reach] = &[
        Reach::Direct,
        #[cfg(unix)]
        Reach::LinkToPlanted,
        #[cfg(unix)]
        Reach::LinkUnderPlanted,
    ];

    /// `root/<top>/d0/d1/d2`, made.
    fn three_deep(root: &Path, top: &str) -> PathBuf {
        let dir = root.join(top).join("d0/d1/d2");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Every name, entry kind, height and way of reaching the directory a
    /// constructor is asked to make a directory in: the entry is found above
    /// the new directory, and each constructor refuses, naming it. Height 0
    /// is the asked-for directory itself, which holds the new one.
    #[test]
    fn an_entry_above_by_any_route_is_refused() {
        for &(name, reader) in SEARCHED_NAMES {
            for &entry in ENTRIES {
                for height in 0..=3 {
                    for &reach in REACHES {
                        let case = format!("{name} as {entry:?}, {height} up, {reach:?}");
                        let root = unchecked_root();
                        let target = three_deep(root.path(), "tree");
                        let (asked, planted_dir) = match reach {
                            Reach::Direct => {
                                let planted = target.ancestors().nth(height).unwrap().to_path_buf();
                                (target, planted)
                            }
                            #[cfg(unix)]
                            Reach::LinkToPlanted => {
                                let link = root.path().join("link");
                                std::os::unix::fs::symlink(&target, &link).unwrap();
                                let planted = target.ancestors().nth(height).unwrap().to_path_buf();
                                (link, planted)
                            }
                            #[cfg(unix)]
                            Reach::LinkUnderPlanted => {
                                // Height 0 is the link itself, which is the target:
                                // planting there is the direct case, so plant the
                                // link one level deeper than its own directory.
                                let link_dir = three_deep(root.path(), "beside");
                                let link = link_dir.join("link");
                                std::os::unix::fs::symlink(&target, &link).unwrap();
                                let planted =
                                    link.ancestors().nth(height.max(1)).unwrap().to_path_buf();
                                (link, planted)
                            }
                        };
                        let planted = planted_dir.join(name);
                        plant(&planted, entry);
                        let new = asked.join("new");
                        fs::create_dir(&new).unwrap();
                        let found = searched_entry_above(&new);
                        let found_dir = found.as_ref().and_then(|(p, _)| p.parent());
                        assert!(
                            found_dir.is_some_and(|d| {
                                fs::canonicalize(d).unwrap()
                                    == fs::canonicalize(&planted_dir).unwrap()
                            }) && found.as_ref().is_some_and(|(p, r)| {
                                // A case-insensitive file system finds the entry under
                                // the first spelling probed; every spelling of one name
                                // shares its reader.
                                p.file_name()
                                    .and_then(|n| n.to_str())
                                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
                                    && *r == reader
                            }),
                            "{case}: found {found:?}"
                        );
                        let builder = Builder::new();
                        let constructors: [(&str, &dyn Fn() -> io::Result<TempDir>); 2] = [
                            ("new_in", &|| new_in(&asked)),
                            ("from_builder_in", &|| from_builder_in(&builder, &asked)),
                        ];
                        for (constructor, make) in constructors {
                            let refused = catch_unwind_silent(|| make().map(|_| ()))
                                .expect_err(&format!("{case}: {constructor} made the directory"));
                            let message = refused
                                .downcast_ref::<String>()
                                .cloned()
                                .unwrap_or_default();
                            assert!(
                                message
                                    .to_ascii_lowercase()
                                    .contains(&name.to_ascii_lowercase())
                                    && message.contains(reader),
                                "{case}: {constructor} refused with {message:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// A tree with only near-miss names above it is made, by every
    /// constructor that takes a directory, and nothing is found.
    #[test]
    fn near_misses_above_are_not_refused() {
        let root = unchecked_root();
        let asked = root.path().join("tree/d0");
        fs::create_dir_all(&asked).unwrap();
        for &(name, _) in SEARCHED_NAMES {
            fs::write(root.path().join("tree").join(format!("{name}.bak")), "").unwrap();
            fs::write(root.path().join(format!("x{name}")), "").unwrap();
        }
        // A searched name beside the tree, in a directory no search from it
        // climbs through.
        let sibling = root.path().join("sibling");
        fs::create_dir(&sibling).unwrap();
        for &(name, _) in SEARCHED_NAMES {
            fs::write(sibling.join(name), "{}").unwrap();
        }
        let new = asked.join("new");
        fs::create_dir(&new).unwrap();
        assert_eq!(searched_entry_above(&new).map(|(p, _)| p), None);
        assert!(new_in(&asked).is_ok());
        assert!(from_builder_in(Builder::new().prefix("p"), &asked).is_ok());
    }
}
