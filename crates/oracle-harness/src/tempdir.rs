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
//! [`SEARCHED_NAMES`], or if whether one does cannot be looked up. That environment is hostile to the harness, and a loud
//! refusal is the answer the repository's `AGENTS.md` asks of a tool in one.
//! Each crate whose tests make trees bans, in its `clippy.toml`, the two
//! routes into the temporary directory: `tempfile`'s directory constructors,
//! and `std::env::temp_dir` and `tempfile::env::temp_dir`, from which a root
//! could be built by hand. A root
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
///
/// # Panics
///
/// Panics if `dir` is relative: the directories above a relative spelling
/// depend on the working directory, which is not the test's to choose.
pub fn new_in(dir: impl AsRef<Path>) -> io::Result<TempDir> {
    let dir = absolute_base(dir.as_ref());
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
///
/// # Panics
///
/// Panics if `dir` is relative, as [`new_in`] does.
pub fn from_builder_in(builder: &Builder<'_, '_>, dir: impl AsRef<Path>) -> io::Result<TempDir> {
    let dir = absolute_base(dir.as_ref());
    #[allow(
        clippy::disallowed_methods,
        reason = "this module is the checked wrapper"
    )]
    checked(builder.tempdir_in(dir))
}

fn absolute_base(dir: &Path) -> &Path {
    assert!(
        dir.is_absolute(),
        "refusing to make a test tree under the relative path {}: the directories above it \
         depend on the working directory (#1193)",
        dir.display()
    );
    dir
}

fn checked(made: io::Result<TempDir>) -> io::Result<TempDir> {
    let dir = made?;
    let names = || {
        SEARCHED_NAMES
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(", ")
    };
    match searched_entry_above(dir.path()) {
        Ok(None) => Ok(dir),
        Ok(Some((entry, reader))) => panic!(
            "refusing to make a test tree at {}: {} is above it, and {reader} reads such an \
             entry above a project, so the test's answer would depend on it. \
             Set TMPDIR to a directory with none of {} above it (#1193).",
            dir.path().display(),
            entry.display(),
            names(),
        ),
        Err(unchecked) => panic!(
            "refusing to make a test tree at {}: whether any of {} is above it could not be \
             checked: {unchecked} (#1193).",
            dir.path().display(),
            names(),
        ),
    }
}

/// The first entry of a [`SEARCHED_NAMES`] name in a directory strictly above
/// `dir`, with the search that reads it. The directories above are taken both
/// as `dir` is spelt and as it resolves: our own walks follow the spelling,
/// and the .NET host walks the physical path. `dir` is absolute and exists,
/// as a directory a constructor has just made is and does. Only a lookup that finds nothing counts as absence: any other
/// failure, to resolve `dir` or to look an entry up, is the error, naming
/// the path.
fn searched_entry_above(dir: &Path) -> io::Result<Option<(PathBuf, &'static str)>> {
    let naming = |path: &Path| {
        let path = path.to_path_buf();
        move |error: io::Error| io::Error::new(error.kind(), format!("{}: {error}", path.display()))
    };
    assert!(dir.is_absolute(), "{} is relative", dir.display());
    let resolved = std::fs::canonicalize(dir).map_err(naming(dir))?;
    for spelling in [dir, &resolved] {
        for above in spelling.ancestors().skip(1) {
            for &(name, reader) in SEARCHED_NAMES {
                let entry = above.join(name);
                match std::fs::symlink_metadata(&entry) {
                    Ok(_) => return Ok(Some((entry, reader))),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(naming(&entry)(error)),
                }
            }
        }
    }
    Ok(None)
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
    /// the new directory, and each constructor refuses, naming the entry's
    /// path and the search that reads it. Height 0 is the
    /// asked-for directory itself, which holds the new one.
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
                        let found = searched_entry_above(&new).unwrap();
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
                        let (found_entry, _) = found.unwrap();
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
                                message.contains(&format!(
                                    "{} is above it, and {reader} reads",
                                    found_entry.display()
                                )),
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
        assert_eq!(searched_entry_above(&new).unwrap().map(|(p, _)| p), None);
        assert!(new_in(&asked).is_ok());
        assert!(from_builder_in(Builder::new().prefix("p"), &asked).is_ok());
    }

    /// A directory whose ancestors cannot be searched is not taken for one
    /// with nothing above it: the check fails, naming the path. A process
    /// the permission does not bind (root, say) can search them anyway, so
    /// there the state cannot be made, and the case says so.
    #[cfg(unix)]
    #[test]
    fn an_unsearchable_directory_above_is_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let root = unchecked_root();
        let locked = root.path().join("locked");
        let new = locked.join("d0/new");
        fs::create_dir_all(&new).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let searchable = fs::read_dir(&locked).is_ok();
        let checked = searched_entry_above(&new);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        if searchable {
            eprintln!("this process searches a mode-000 directory, so the state is unmakeable");
            return;
        }
        let error = checked.expect_err("an unsearchable directory was taken for an empty one");
        assert!(
            error.to_string().contains(&new.display().to_string()),
            "{error}"
        );
    }

    /// A relative base is refused before anything is made: what lies above
    /// it depends on the working directory.
    #[test]
    fn a_relative_base_is_refused() {
        let builder = Builder::new();
        let constructors: [(&str, &dyn Fn() -> io::Result<TempDir>); 2] = [
            ("new_in", &|| new_in("relative/base")),
            ("from_builder_in", &|| {
                from_builder_in(&builder, "relative/base")
            }),
        ];
        for (constructor, make) in constructors {
            let refused = catch_unwind_silent(|| make().map(|_| ()))
                .expect_err(&format!("{constructor} took a relative base"));
            let message = refused
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_default();
            assert!(
                message.contains("relative path relative/base"),
                "{message:?}"
            );
        }
    }

    /// The names the module's documentation promises to refuse, written out
    /// here rather than read from [`SEARCHED_NAMES`], so that dropping one
    /// from the list fails a test.
    const PROMISED: &[&str] = &[
        "global.json",
        "Directory.Build.props",
        "Directory.Build.targets",
        "Directory.Build.rsp",
        "Directory.Packages.props",
        "nuget.config",
        "NuGet.config",
        "NuGet.Config",
    ];

    const DEFAULT_ROUTE_VAR: &str = "BORZOI_TEMPDIR_DEFAULT_ROUTE_CASE";
    const DEFAULT_ROUTE_CHILD: &str = "tempdir::tests::default_route_child";

    /// The constructors that take no base make their directory in the
    /// process's `TMPDIR`, so each case runs in a child copy of this binary
    /// whose `TMPDIR` is a fixture holding one promised name: [`new`] and
    /// [`from_builder`] each refuse, naming the planted entry's path.
    #[cfg(unix)]
    #[test]
    fn the_default_route_refuses_every_promised_name() {
        for &name in PROMISED {
            let root = unchecked_root();
            let tmp = fs::canonicalize(root.path()).unwrap().join("tmp");
            fs::create_dir(&tmp).unwrap();
            let planted = tmp.join(name);
            fs::write(&planted, "{}").unwrap();
            let mut cmd =
                std::process::Command::new(std::env::current_exe().expect("this test binary"));
            cmd.args([
                "--exact",
                DEFAULT_ROUTE_CHILD,
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("TMPDIR", &tmp)
            .env(DEFAULT_ROUTE_VAR, &planted);
            let out = crate::BoundedCommand::new(cmd)
                .timeout(std::time::Duration::from_secs(300))
                .run()
                .unwrap_or_else(|e| panic!("{name}: the child did not run: {e}"));
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success()
                    && stdout.contains("default-route: new refused, from_builder refused"),
                "{name}: {}\n--- stdout ---\n{stdout}\n--- stderr ---\n{}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    /// The child entry for [`the_default_route_refuses_every_promised_name`]:
    /// in a child, whose `TMPDIR` holds the entry the parent planted, each
    /// constructor that takes no base must refuse, naming it. Run from the
    /// parent's own sweep (`--ignored`), it finds no case and returns.
    #[test]
    #[ignore = "child-process entry for the_default_route_refuses_every_promised_name"]
    fn default_route_child() {
        let Some(planted) = crate::stack_probe::requested_case(DEFAULT_ROUTE_VAR) else {
            return;
        };
        let builder = Builder::new();
        let constructors: [(&str, &dyn Fn() -> io::Result<TempDir>); 2] =
            [("new", &new), ("from_builder", &|| from_builder(&builder))];
        let verdicts: Vec<String> = constructors
            .into_iter()
            .map(|(constructor, make)| {
                // A case-insensitive file system finds the entry under the
                // first spelling probed, so the path is compared without case.
                match catch_unwind_silent(|| make().map(|_| ())) {
                    Err(refused) => {
                        let message = refused
                            .downcast_ref::<String>()
                            .cloned()
                            .unwrap_or_default();
                        if message
                            .to_lowercase()
                            .contains(&format!("{} is above it", planted.to_lowercase()))
                        {
                            format!("{constructor} refused")
                        } else {
                            format!("{constructor} refused with {message:?}")
                        }
                    }
                    Ok(made) => format!("{constructor} made a directory ({made:?})"),
                }
            })
            .collect();
        crate::stack_probe::report(&format!("default-route: {}", verdicts.join(", ")));
    }
}
