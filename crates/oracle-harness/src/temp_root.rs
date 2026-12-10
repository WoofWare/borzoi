//! Whether the temporary directory test trees are made in has a file in or
//! above it that a tool's upward search would read.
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
//! So every test target of this crate and of each package that depends on it
//! (its library's unit tests, its binaries' and each integration test)
//! registers a sentinel test calling [`assert_clean`] with
//! [`temp_root_sentinel!`](crate::temp_root_sentinel) in its root file, which
//! `every_test_target_runs_the_sentinel` checks against `cargo metadata`.
//! Cargo stops a run at the first target that fails, and whichever target
//! that is fails its sentinel too, so a run whose temporary directory has a
//! listed name in or above it has a failing test that names the file. Its
//! neighbours still fail too, each with its own symptom; the sentinel is the
//! one that names the cause.
//!
//! The claim is the names in [`SEARCHED_NAMES`], no more (#1441), and the
//! temporary directory only: a root built under another directory
//! (`CARGO_TARGET_TMPDIR`, a literal path) is not checked (#1442).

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
    (
        "Directory.Packages.props",
        "NuGet's central package management",
    ),
    ("nuget.config", "NuGet's settings search"),
    ("NuGet.config", "NuGet's settings search"),
    ("NuGet.Config", "NuGet's settings search"),
];

/// The first entry, of any kind, of a [`SEARCHED_NAMES`] name in `root` or a
/// directory above it, with the search that reads it. The directories are
/// taken as `root` is spelt, then as it resolves: our own walks follow the
/// spelling, and the .NET host walks the physical path. Only a lookup that
/// finds nothing counts as absence: any other failure, to look an entry up
/// or to resolve `root`, is the error, naming the path.
pub fn searched_entry_at_or_above(root: &Path) -> io::Result<Option<(PathBuf, &'static str)>> {
    let naming = |path: &Path| {
        let path = path.to_path_buf();
        move |error: io::Error| io::Error::new(error.kind(), format!("{}: {error}", path.display()))
    };
    let walk = |spelling: &Path| -> io::Result<Option<(PathBuf, &'static str)>> {
        for dir in spelling.ancestors() {
            for &(name, reader) in SEARCHED_NAMES {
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

/// `Ok` if `root` has no [`SEARCHED_NAMES`] entry in or above it, else the
/// failure to report, naming the entry and the search that reads it, or the
/// path that could not be checked.
pub fn check(root: &Path) -> Result<(), String> {
    let names = || {
        SEARCHED_NAMES
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(", ")
    };
    match searched_entry_at_or_above(root) {
        Ok(None) => Ok(()),
        Ok(Some((entry, reader))) => Err(format!(
            "the temporary directory {} has {} in or above it, and {reader} reads such an \
             entry above a project, so the answers of tests that make trees there depend on \
             it. Set TMPDIR to a directory with none of {} in or above it (#1193).",
            root.display(),
            entry.display(),
            names(),
        )),
        Err(unchecked) => Err(format!(
            "whether the temporary directory {} has any of {} in or above it could not be \
             checked: {unchecked} (#1193).",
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
    if let Err(message) = check(&root) {
        panic!("{message}");
    }
}

/// Registers the sentinel test, `temp_root_holds_no_searched_file`, which
/// calls [`assert_clean`]. Every test target of this crate and of each package
/// that depends on it has, at the top level of its root file, the lines
///
/// ```text
/// #[cfg(test)]
/// borzoi_oracle_harness::temp_root_sentinel!();
/// ```
///
/// (`crate::` in the harness's own library), and
/// `every_test_target_runs_the_sentinel` fails on one that lacks them. The
/// `cfg` is on the invocation because a library built for another crate's
/// tests does not link its own dev-dependencies. The test's attributes live
/// here, so a target cannot drop or ignore its sentinel without dropping the
/// lines.
#[macro_export]
macro_rules! temp_root_sentinel {
    () => {
        /// The temporary directory this run's test trees are made in has none
        /// of the names the .NET host, MSBuild or NuGet search upward for in
        /// or above it (#1193).
        #[test]
        fn temp_root_holds_no_searched_file() {
            $crate::temp_root::assert_clean();
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The lines that register the sentinel in a target's root file, as the
    /// harness's own library spells them and as every other target does.
    /// Only the whole lines count, so a commented-out or nested pair does not.
    const SENTINEL_LINES: [&str; 2] = [
        "#[cfg(test)]\ncrate::temp_root_sentinel!();\n",
        "#[cfg(test)]\nborzoi_oracle_harness::temp_root_sentinel!();\n",
    ];

    /// Every test target of this crate and of each package that depends on
    /// it runs the sentinel. Cargo runs a package's targets one after
    /// another and stops at the first that fails, so a target that fails on
    /// a decoy before the sentinel's target runs would end the run without
    /// the name.
    #[test]
    fn every_test_target_runs_the_sentinel() {
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
        let mut cargo = std::process::Command::new(env!("CARGO"));
        cargo.args([
            "metadata",
            "--no-deps",
            "--offline",
            "--format-version",
            "1",
            "--manifest-path",
            manifest,
        ]);
        let output = borzoi_spawn::BoundedCommand::new(cargo).run_ok("cargo metadata");
        let metadata: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("cargo metadata's JSON");
        let harness = env!("CARGO_PKG_NAME");
        let packages = metadata["packages"].as_array().expect("a package list");
        let hosts: Vec<&serde_json::Value> = packages
            .iter()
            .filter(|package| {
                package["name"] == harness
                    || package["dependencies"]
                        .as_array()
                        .expect("a dependency list")
                        .iter()
                        .any(|dependency| dependency["name"] == harness)
            })
            .collect();
        assert!(
            hosts.len() > 1,
            "the harness and the packages that depend on it: {hosts:?}"
        );
        let mut checked = 0;
        let mut missing = Vec::new();
        for package in hosts {
            for target in package["targets"].as_array().expect("a target list") {
                if target["test"] != true {
                    continue;
                }
                let root = target["src_path"].as_str().expect("a target root");
                let text = fs::read_to_string(root).expect("a target's root file");
                checked += 1;
                let registered = SENTINEL_LINES
                    .iter()
                    .any(|lines| text.starts_with(lines) || text.contains(&format!("\n{lines}")));
                if !registered {
                    missing.push(format!(
                        "{} {} `{}` ({root})",
                        package["name"], target["kind"], target["name"]
                    ));
                }
            }
        }
        assert!(checked > 0, "no test target was checked");
        assert!(
            missing.is_empty(),
            "these test targets have no top-level `#[cfg(test)]` \
             `borzoi_oracle_harness::temp_root_sentinel!();` pair of lines in their root file, so \
             a run they fail first ends before a sentinel names a decoy (#1193):\n{}",
            missing.join("\n")
        );
    }

    /// A root for a fixture, made in the temporary directory the sentinel
    /// above checks.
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
                        let found = searched_entry_at_or_above(&root).unwrap();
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
                        let message = check(&root).expect_err(&case);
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
        assert_eq!(searched_entry_at_or_above(&root).unwrap(), None);
        assert_eq!(check(&root), Ok(()));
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
        let found = searched_entry_at_or_above(&root);
        let checked = check(&root);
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

    /// A root that does not resolve is an error, not an empty directory.
    #[test]
    fn an_absent_root_is_an_error() {
        let fixture = fixture_root();
        let root = fixture.path().join("absent");
        let error = searched_entry_at_or_above(&root).expect_err("an absent root resolved");
        assert!(
            error.to_string().contains(&root.display().to_string()),
            "{error}"
        );
        assert!(check(&root).is_err_and(|m| m.contains("could not be checked")));
    }
}
