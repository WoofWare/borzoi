//! Check whether a test project could inherit settings from its surroundings.
//!
//! For example, a test might create a project under `/tmp/case`. If another
//! process left `Directory.Build.props` in `/tmp`, MSBuild can import it
//! when it builds the project. A failure in an unrelated test may be the
//! first sign that this file exists. The checks here name the file and
//! show which directory to move.
//!
//! # Which check to use
//!
//! - Call [`assert_clean`] in the library test `temp_root_holds_no_searched_file`.
//!   This checks the temporary directory used by the process.
//!   `tools/ci/temp-root-sentinels.sh` checks that each package using this
//!   crate runs this test.
//! - If integration tests create projects under `CARGO_TARGET_TMPDIR`, call
//!   [`assert_target_tmpdir_clean`] in `target_tmpdir_holds_no_searched_file`
//!   in that test binary. Moving `CARGO_TARGET_DIR` also moves this directory.
//! - To check a particular directory and handle any error yourself, use
//!   [`check`] or [`searched_entry_at_or_above`].
//!
//! # Limits
//!
//! Each check takes a snapshot. A file created afterwards can still affect
//! the tests. A filtered test run can skip the checks entirely. Cargo usually
//! runs library tests first, but the checks don't depend on that order.
//!
//! The checks cover [`SEARCHED_NAMES`] only. Tools may look for other names
//! or search from another location, such as the directory where a test
//! starts `dotnet`. We don't check locations selected by a test itself,
//! such as a literal path or `BORZOI_PATH_SPELLING_ROOT`. We also omit `.git`
//! because Cargo normally puts the target directory inside this repository.

use std::io;
use std::path::{Path, PathBuf};

/// Names to look for and the tool or setting each one can affect.
/// The list covers known searches by .NET, MSBuild, NuGet and Borzoi.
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
    (
        "Directory.Parse.config",
        "MSBuild's parse configuration search, and borzoi-msbuild's",
    ),
    // The SDK's Roslyn targets (`Microsoft.Managed.Core.targets`,
    // `_AllDirectoriesAbove`), which C# and Visual Basic projects import and
    // F# projects do not, look for these in every directory above a project's
    // `Compile` items and hand what they find to the compiler: the tests build
    // C# projects (the sidecar's, NuGet restores').
    (
        ".editorconfig",
        "the SDK's Roslyn targets' .editorconfig search",
    ),
    (
        ".globalconfig",
        "the SDK's Roslyn targets' .globalconfig search",
    ),
];

/// [`FixtureStore::open`](crate::fixture_store::FixtureStore::open)
/// ignores these names above its root. The store supplies source files
/// directly to FCS, so we assume the SDK won't build them. A project
/// in a test's temporary directory still gets the full check.
pub const NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE: &[&str] = &[".editorconfig", ".globalconfig"];

/// Look for the first entry in `names` in `root` or any parent directory.
/// Search the path as supplied, then repeat with symlinks resolved.
/// Return the path and its associated description. Even a directory or
/// dangling symlink counts as a match.
///
/// # Errors
///
/// Returns the path and I/O error if a lookup fails for a reason other
/// than a missing entry, or if `root` can't be resolved.
pub fn searched_entry_at_or_above(
    root: &Path,
    names: &[(&'static str, &'static str)],
) -> io::Result<Option<(PathBuf, &'static str)>> {
    let naming = |path: &Path| {
        let path = path.to_path_buf();
        move |error: io::Error| io::Error::new(error.kind(), format!("{}: {error}", path.display()))
    };
    // Borzoi can follow the path as written. The .NET host can start
    // at the physical directory instead. Either search may find a file.
    let walk = |spelling: &Path| -> io::Result<Option<(PathBuf, &'static str)>> {
        for dir in spelling.ancestors() {
            for &(name, reader) in names {
                let entry = dir.join(name);
                match std::fs::symlink_metadata(&entry) {
                    Ok(_) => return Ok(Some((entry, reader))),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(naming(&entry)(error)),
                }
            }
        }
        Ok(None)
    };
    if let Some(found) = walk(root)? {
        return Ok(Some(found));
    }
    let resolved = std::fs::canonicalize(root).map_err(naming(root))?;
    walk(&resolved)
}

/// Which directory the test uses. This determines the advice in error messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Root {
    /// The temporary directory selected by `TMPDIR`.
    TempDir,
    /// Cargo's `CARGO_TARGET_TMPDIR` for integration tests.
    TargetTmpdir,
}

impl Root {
    /// The directory, as a failure message names it.
    fn name(self) -> &'static str {
        match self {
            Root::TempDir => "the temporary directory",
            Root::TargetTmpdir => "cargo's test-tree directory CARGO_TARGET_TMPDIR",
        }
    }

    /// The variable that moves the directory.
    fn variable(self) -> &'static str {
        match self {
            Root::TempDir => "TMPDIR",
            Root::TargetTmpdir => "CARGO_TARGET_DIR (or cargo's --target-dir)",
        }
    }
}

/// Check `root` and its parents for names in [`SEARCHED_NAMES`].
/// Use `kind` to identify the directory in the error message.
///
/// # Errors
///
/// Returns a message naming the entry, the tool it could affect and
/// how to move the directory. If a lookup fails, the message identifies
/// the path we couldn't check.
pub fn check(root: &Path, kind: Root) -> Result<(), String> {
    // borzoi-msbuild checks the list against the paths its evaluator
    // probes above two fixture projects. We maintain the SDK and NuGet
    // entries by hand. We don't trace every dotnet lookup (#1441).
    let names = || {
        SEARCHED_NAMES
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(", ")
    };
    match searched_entry_at_or_above(root, SEARCHED_NAMES) {
        Ok(None) => Ok(()),
        Ok(Some((entry, reader))) => Err(format!(
            "Tests using {} {} may pick up {} through {reader}. \
             Set {} to a directory without any of the following entries \
             in that directory or its parents (#1193): {}.",
            kind.name(),
            root.display(),
            entry.display(),
            kind.variable(),
            names(),
        )),
        Err(unchecked) => Err(format!(
            "The configuration files affecting {} {} could not be checked. \
             {unchecked}. Searched names (#1193): {}.",
            kind.name(),
            root.display(),
            names(),
        )),
    }
}

/// Check the process's temporary directory and its parents.
///
/// # Panics
///
/// Panics if [`check`] finds a matching entry or can't complete the search.
pub fn assert_clean() {
    #[allow(
        clippy::disallowed_methods,
        reason = "the directory the run's test trees are made in is the subject"
    )]
    let root = std::env::temp_dir();
    if let Err(message) = check(&root, Root::TempDir) {
        panic!("{message}");
    }
}

/// Check Cargo's temporary directory for integration tests and its
/// parents. Pass `Path::new(env!("CARGO_TARGET_TMPDIR"))` from the
/// integration test. Cargo defines the variable when compiling that test.
///
/// # Panics
///
/// Panics if [`check`] finds a matching entry or can't complete the search.
pub fn assert_target_tmpdir_clean(root: &Path) {
    if let Err(message) = check(root, Root::TargetTmpdir) {
        panic!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Create a fixture under the temporary directory that [`assert_clean`] checks.
    fn fixture_root() -> tempfile::TempDir {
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

    /// Put the entry above the path we pass in, the path it resolves
    /// to, or both.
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

    /// Create `fixture/<top>/d0/d1/d2` and return its path.
    fn three_deep(fixture: &Path, top: &str) -> PathBuf {
        let dir = fixture.join(top).join("d0/d1/d2");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Check that the diagnostic identifies the entry and the search
    /// that could read it, including when a symlink changes the path.
    #[test]
    fn finds_configuration_along_both_logical_and_physical_paths() {
        for &(name, reader) in SEARCHED_NAMES {
            for &entry in ENTRIES {
                for height in 0..=3 {
                    for &reach in REACHES {
                        let case = format!("{name} as {entry:?}, {height} up, {reach:?}");
                        let fixture = fixture_root();
                        let target = three_deep(fixture.path(), "tree");
                        let (root, planted_dir) = match reach {
                            Reach::Direct => {
                                let planted = target.ancestors().nth(height).unwrap().to_path_buf();
                                (target, planted)
                            }
                            #[cfg(unix)]
                            Reach::LinkToPlanted => {
                                let link = fixture.path().join("link");
                                std::os::unix::fs::symlink(&target, &link).unwrap();
                                let planted = target.ancestors().nth(height).unwrap().to_path_buf();
                                (link, planted)
                            }
                            #[cfg(unix)]
                            Reach::LinkUnderPlanted => {
                                // Height 0 is the link itself, which is the target:
                                // planting there is the direct case, so plant one
                                // level up at least.
                                let link = three_deep(fixture.path(), "beside").join("link");
                                std::os::unix::fs::symlink(&target, &link).unwrap();
                                let planted =
                                    link.ancestors().nth(height.max(1)).unwrap().to_path_buf();
                                (link, planted)
                            }
                        };
                        plant(&planted_dir.join(name), entry);
                        let found = searched_entry_at_or_above(&root, SEARCHED_NAMES).unwrap();
                        let Some((found_entry, found_reader)) = found else {
                            panic!("{case}: nothing found");
                        };
                        // A case-insensitive file system finds the entry under the
                        // first spelling probed; every spelling of one name shares
                        // its reader.
                        assert!(
                            fs::canonicalize(found_entry.parent().unwrap()).unwrap()
                                == fs::canonicalize(&planted_dir).unwrap()
                                && found_entry
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
                                && found_reader == reader,
                            "{case}: found {found_entry:?} ({found_reader})"
                        );
                        let message = check(&root, Root::TempDir).expect_err(&case);
                        assert!(
                            message
                                .contains(&format!("{} through {reader}", found_entry.display())),
                            "{case}: {message}"
                        );
                    }
                }
            }
        }
    }

    /// Ignore similar names in parent directories and exact matches in siblings.
    #[test]
    fn near_misses_are_not_found() {
        let fixture = fixture_root();
        let root = fixture.path().join("tree/d0");
        fs::create_dir_all(&root).unwrap();
        for &(name, _) in SEARCHED_NAMES {
            fs::write(root.join(format!("{name}.bak")), "").unwrap();
            fs::write(fixture.path().join("tree").join(format!("x{name}")), "").unwrap();
        }
        let sibling = fixture.path().join("sibling");
        fs::create_dir(&sibling).unwrap();
        for &(name, _) in SEARCHED_NAMES {
            fs::write(sibling.join(name), "{}").unwrap();
        }
        assert_eq!(
            searched_entry_at_or_above(&root, SEARCHED_NAMES).unwrap(),
            None
        );
        assert_eq!(check(&root, Root::TempDir), Ok(()));
    }

    /// Report a permission error if this process can't read the directory.
    /// Some users can read it even with all permission bits cleared.
    #[cfg(unix)]
    #[test]
    fn an_unsearchable_root_is_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = fixture_root();
        let root = fixture.path().join("locked");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o000)).unwrap();
        let searchable = fs::read_dir(&root).is_ok();
        let found = searched_entry_at_or_above(&root, SEARCHED_NAMES);
        let checked = check(&root, Root::TempDir);
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        if searchable {
            eprintln!("this process searches a mode-000 directory, so the state is unmakeable");
            return;
        }
        let error = found.expect_err("an unsearchable root was taken for an empty one");
        assert!(
            error.to_string().contains(&root.display().to_string()),
            "{error}"
        );
        assert!(
            checked.is_err_and(|m| m.contains("could not be checked")),
            "an unsearchable root passed the check"
        );
    }

    /// Identify configuration files used by the parser or SDK.
    #[test]
    fn reports_parser_and_sdk_configuration_in_parent_directories() {
        for name in ["Directory.Parse.config", ".editorconfig", ".globalconfig"] {
            let fixture = fixture_root();
            let root = three_deep(fixture.path(), "tree");
            let planted = fixture.path().join("tree").join(name);
            fs::write(&planted, "").unwrap();
            let message = check(&root, Root::TempDir).expect_err(name);
            assert!(
                message.contains(&format!("pick up {} through", planted.display())),
                "{name}: {message}"
            );
        }
    }

    /// The diagnostic must identify the entry, the directory and how to move it.
    #[test]
    fn cargo_directory_diagnostic_names_the_file_and_how_to_move_the_directory() {
        let fixture = fixture_root();
        let root = fixture.path().join("target/tmp");
        fs::create_dir_all(&root).unwrap();
        let planted = fixture.path().join("target/global.json");
        fs::write(&planted, "{}").unwrap();
        let caught =
            crate::panic_silence::catch_unwind_silent(|| assert_target_tmpdir_clean(&root));
        let payload = caught.expect_err("a target directory with global.json above passed");
        let message = payload
            .downcast_ref::<String>()
            .cloned()
            .expect("a formatted panic message");
        for part in [
            planted.display().to_string(),
            root.display().to_string(),
            "CARGO_TARGET_DIR".to_owned(),
        ] {
            assert!(message.contains(&part), "{part:?} is not in: {message}");
        }
        let clean = fixture.path().join("clean/tmp");
        fs::create_dir_all(&clean).unwrap();
        assert_target_tmpdir_clean(&clean);
    }

    /// A root that does not resolve is an error, not an empty directory.
    #[test]
    fn an_absent_root_is_an_error() {
        let fixture = fixture_root();
        let root = fixture.path().join("absent");
        let error =
            searched_entry_at_or_above(&root, SEARCHED_NAMES).expect_err("an absent root resolved");
        assert!(
            error.to_string().contains(&root.display().to_string()),
            "{error}"
        );
        assert!(check(&root, Root::TempDir).is_err_and(|m| m.contains("could not be checked")));
    }
}
