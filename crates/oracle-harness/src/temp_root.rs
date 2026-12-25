//! Whether a directory test trees are made in (the temporary directory, or
//! cargo's `CARGO_TARGET_TMPDIR`) has a file in or above it that a tool's
//! upward search would read.
//!
//! .NET's SDK selection, MSBuild's `Directory.Build.*` imports and response
//! files, and NuGet's central package management and settings each search
//! upward from a project for a file of a fixed name and read what they find.
//! A tree a test makes in the temporary directory therefore reads whatever
//! another process left in or above it: decoys of four of these names in
//! `TMPDIR` changed the answers of 273 tests across `borzoi`,
//! `borzoi-msbuild` and `borzoi-nuget` (#1193). Some of those searches are
//! made by the real `dotnet` processes the tests start, which no bound in our
//! code reaches.
//!
//! So the library unit tests of this crate and of each package that depends
//! on it (`borzoi-cst`, `borzoi-sema`, `borzoi-assembly`,
//! `borzoi-corpus-diff`, `borzoi-msbuild`, `borzoi-nuget`, `borzoi-print` and
//! `borzoi`) have a sentinel test, `temp_root_holds_no_searched_file`, calling
//! [`assert_clean`]; `tools/ci/temp-root-sentinels.sh` fails in CI on a package
//! that lacks one. An unfiltered `cargo test -p` of one of those nine
//! packages runs its library's unit tests first, so a run whose temporary
//! directory has a [`SEARCHED_NAMES`] entry in or above it fails the sentinel
//! there, and the message names the file. The library's other tests may fail
//! beside it, each with its own symptom; the sentinel is the one that names
//! the cause.
//!
//! Integration tests make trees under `CARGO_TARGET_TMPDIR` too, which sits in
//! the target directory and so moves with `CARGO_TARGET_DIR` (to
//! `/private/tmp/...`, say). The `tests/all` binaries of the four packages
//! whose tests build trees there and use this crate (`borzoi`,
//! `borzoi-msbuild`, `borzoi-assembly` and `borzoi-sema`) have a test
//! `target_tmpdir_holds_no_searched_file` calling
//! [`assert_target_tmpdir_clean`], which fails naming the file, the directory
//! and `CARGO_TARGET_DIR`. It does not run first: the binary's other tests may
//! fail beside it, and it is the one that names the cause. `borzoi-cst`'s and
//! `borzoi-nuget`'s tests make nothing there. `borzoi-verdict`'s do, but that
//! crate does not depend on this one, and its tree is a copy of a Rust crate,
//! which no .NET tool reads.
//!
//! Not claimed:
//!
//! - That a library's unit tests run first is cargo's observed order, stated
//!   and not checked.
//! - A run that selects targets (`--test all`, `--bin`) or filters tests is
//!   a filtered run, and may run no sentinel; likewise a run that leaves out
//!   `tests/all` runs no check of `CARGO_TARGET_TMPDIR`.
//! - The check for a missing sentinel runs with this crate's CI job, so a
//!   change under one other crate that deletes or disables its sentinel is
//!   caught by the next run of that job, not by its own.
//! - The check runs once, when the sentinel runs: a file that appears
//!   partway through a run is not seen.
//! - The names in [`SEARCHED_NAMES`], no more. `borzoi-msbuild`'s
//!   `every_name_probed_above_the_tree_is_a_searched_name` holds the list to
//!   every name that crate's evaluator probes above two fixture projects'
//!   trees (the `Directory.Build.*` walks, the `Directory.Build.rsp` search
//!   and the parse configuration's). Its `global.json` walk, which the LSP
//!   and the target-framework reader call and the evaluator does not, and
//!   the SDK's C# targets' `.editorconfig` and `.globalconfig` searches were
//!   read off the source and the pinned SDK by hand. `borzoi-nuget`'s settings walk is outside that
//!   check; it probes only the three `nuget.config` spellings, which are
//!   listed. Names the real `dotnet` processes look up in their own code are
//!   not traced, so not claimed (#1441).
//! - A root at a literal path (`/tmp/...`, or `<repository>/target`, where
//!   `borzoi`'s C# sidecar tests build their fixtures whatever
//!   `CARGO_TARGET_DIR` says), or in a directory a selector variable chooses
//!   (`BORZOI_PATH_SPELLING_ROOT`, `BORZOI_IMPORT_GRAPH_ROOT`), is not
//!   checked.
//! - The working directory a test starts `dotnet` in (some of
//!   `borzoi-msbuild`'s start it in the crate's own directory), which the
//!   .NET host searches upward for `global.json`, is not checked.
//! - `.git` is not a searched name, though a tool can look for a repository
//!   above a project (the SDK's `Microsoft.Build.Tasks.Git` targets do): the
//!   target directory, and so `CARGO_TARGET_TMPDIR`, sits inside this
//!   repository, whose own `.git` would always be found, and a dotfiles
//!   repository in a home directory, above the fixture store, is common.

use std::io;
use std::path::{Path, PathBuf};

/// The names a tool searches for in and above a project, with the search
/// that reads each.
pub const SEARCHED_NAMES: &[(&str, &str)] = &[
    ("global.json", "the .NET host's SDK selection"),
    ("Directory.Build.props", "MSBuild's Microsoft.Common.props"),
    (
        "Directory.Build.targets",
        "MSBuild's Microsoft.Common.targets",
    ),
    ("Directory.Build.rsp", "MSBuild's response-file search"),
    ("MSBuild.rsp", "a solution's response-file search"),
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

/// The [`SEARCHED_NAMES`] the fixture store does not look for above its root
/// ([`crate::fixture_store::FixtureStore::open`]): the store lives under
/// `$HOME/.cache`, an `.editorconfig` in a home directory is common, and the
/// store's fixtures are the files and trees `borzoi-sema`'s tests hand FCS,
/// which no SDK build reads (stated, not checked). A test tree under such a
/// home (a target directory in a checkout there) still fails its check.
pub const NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE: &[&str] = &[".editorconfig", ".globalconfig"];

/// The first entry, of any kind, of one of `names` in `root` or a directory
/// above it, with the search that reads it. The directories are
/// taken as `root` is spelt, then as it resolves: our own walks follow the
/// spelling, and the .NET host walks the physical path. Only a lookup that
/// finds nothing counts as absence: any other failure, to look an entry up
/// or to resolve `root`, is the error, naming the path.
pub fn searched_entry_at_or_above(
    root: &Path,
    names: &[(&'static str, &'static str)],
) -> io::Result<Option<(PathBuf, &'static str)>> {
    let naming = |path: &Path| {
        let path = path.to_path_buf();
        move |error: io::Error| io::Error::new(error.kind(), format!("{}: {error}", path.display()))
    };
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

/// A directory test trees are rooted in, which a run checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Root {
    /// The process's temporary directory, which `TMPDIR` moves.
    TempDir,
    /// The directory cargo gives an integration test binary for its files,
    /// `CARGO_TARGET_TMPDIR`, under the target directory, which
    /// `CARGO_TARGET_DIR` moves.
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

/// `Ok` if `root`, the directory `kind` names, has no [`SEARCHED_NAMES`]
/// entry in or above it, else the failure to report, naming the entry, the
/// search that reads it and the variable that moves the directory, or the
/// path that could not be checked.
pub fn check(root: &Path, kind: Root) -> Result<(), String> {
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
            "{} {} has {} in or above it, and {reader} reads such an entry above a project, \
             so the answers of tests that make trees there depend on it. Set {} to a \
             directory with none of {} in or above it (#1193).",
            kind.name(),
            root.display(),
            entry.display(),
            kind.variable(),
            names(),
        )),
        Err(unchecked) => Err(format!(
            "whether {} {} has any of {} in or above it could not be checked: {unchecked} \
             (#1193).",
            kind.name(),
            root.display(),
            names(),
        )),
    }
}

/// The sentinel: panics with [`check`]'s message if the process's temporary
/// directory has a [`SEARCHED_NAMES`] entry in or above it.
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

/// Panics with [`check`]'s message if `root`, an integration test binary's
/// `CARGO_TARGET_TMPDIR`, has a [`SEARCHED_NAMES`] entry in or above it.
/// The variable exists only while cargo compiles an integration test, so the
/// binary passes `env!("CARGO_TARGET_TMPDIR")` in.
pub fn assert_target_tmpdir_clean(root: &Path) {
    if let Err(message) = check(root, Root::TargetTmpdir) {
        panic!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A root for a fixture, made in the temporary directory the sentinels
    /// check.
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

    /// How the root is reached, and where the entry is planted: in or above
    /// the root's own path; or above the path a link resolves to, the link's
    /// own spelling holding nothing; or above the link's spelling, where the
    /// path it resolves to holds nothing.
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

    /// `fixture/<top>/d0/d1/d2`, made.
    fn three_deep(fixture: &Path, top: &str) -> PathBuf {
        let dir = fixture.join(top).join("d0/d1/d2");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Every name, entry kind, height and way of reaching the root: the
    /// entry is found, and [`check`] fails naming its path and the search
    /// that reads it. Height 0 is the root itself.
    #[test]
    fn an_entry_in_or_above_by_any_route_is_found() {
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
                            message.contains(&format!(
                                "{} in or above it, and {reader} reads",
                                found_entry.display()
                            )),
                            "{case}: {message}"
                        );
                    }
                }
            }
        }
    }

    /// A root with only near-miss names in or above it, and the real names
    /// beside it, has nothing found.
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

    /// A root whose entries cannot be looked up is not taken for one that
    /// holds none: the check fails, naming the path. A process the
    /// permission does not bind (root, say) can look them up anyway, so
    /// there the state cannot be made, and the case says so.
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

    /// A parse configuration, or a file the SDK's targets hand the compiler,
    /// above a root fails the check, naming it.
    #[test]
    fn a_parse_configuration_or_an_sdk_config_above_is_found() {
        for name in ["Directory.Parse.config", ".editorconfig", ".globalconfig"] {
            let fixture = fixture_root();
            let root = three_deep(fixture.path(), "tree");
            let planted = fixture.path().join("tree").join(name);
            fs::write(&planted, "").unwrap();
            let message = check(&root, Root::TempDir).expect_err(name);
            assert!(
                message.contains(&format!("{} in or above it", planted.display())),
                "{name}: {message}"
            );
        }
    }

    /// The check of the directory cargo gives integration tests their trees
    /// in names the entry, the directory and the variable that moves it.
    #[test]
    fn a_target_tmpdir_with_an_entry_above_it_panics_naming_it() {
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
