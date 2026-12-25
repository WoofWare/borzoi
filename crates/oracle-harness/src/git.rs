//! Running `git` on a repository that a test or a tool names, and on no other.
//!
//! Git exports its repository-local variables (`GIT_DIR`, `GIT_INDEX_FILE`, …)
//! to a hook, and a program run from the hook inherits them. They outrank the
//! working directory and `-C`, so a fixture's `git add` would write the index
//! of the repository the hook runs for, and its `git commit` would commit
//! there. [`git_in`] clears them.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::BoundedCommand;

/// Git's repository-local variables, as `git rev-parse --local-env-vars`
/// names them.
fn local_env_vars() -> Result<Vec<String>, String> {
    let mut cmd = Command::new("git");
    cmd.args(["rev-parse", "--local-env-vars"]);
    let out = BoundedCommand::new(cmd)
        .run()
        .map_err(|e| format!("git rev-parse --local-env-vars: {e}"))?;
    if !out.status.success() {
        return Err("git rev-parse --local-env-vars failed".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect())
}

/// `git -C root`, with Git's repository-local variables cleared.
pub fn git_in(root: &Path) -> Result<Command, String> {
    let mut cmd = Command::new("git");
    for var in local_env_vars()? {
        cmd.env_remove(var);
    }
    cmd.arg("-C").arg(root);
    Ok(cmd)
}

/// Make the fixture directory `root` a Git repository with one commit, holding
/// `paths` (pathspecs relative to `root`, as `git add` takes them).
///
/// # Panics
/// When a `git` command fails.
pub fn commit_fixture(root: &Path, paths: &[&str]) {
    let git = |args: &[&str]| {
        let mut cmd = git_in(root).unwrap_or_else(|e| panic!("{e}"));
        cmd.args([
            "-c",
            "user.name=borzoi",
            "-c",
            "user.email=borzoi@invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args);
        let output = BoundedCommand::new(cmd)
            .timeout(Duration::from_secs(60))
            .run()
            .unwrap_or_else(|e| panic!("git {args:?} in {}: {e}", root.display()));
        assert!(
            output.status.success(),
            "git {args:?} in {}: {}",
            root.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&[&["add", "--"], paths].concat());
    git(&["commit", "-q", "-m", "fixture"]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_runs_without_the_callers_repository_variables() {
        let cmd = git_in(Path::new("/nowhere")).unwrap();
        let cleared: Vec<_> = cmd
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for var in [
            "GIT_DIR",
            "GIT_INDEX_FILE",
            "GIT_WORK_TREE",
            "GIT_OBJECT_DIRECTORY",
        ] {
            assert!(
                cleared.iter().any(|c| c == var),
                "{var} not cleared: {cleared:?}"
            );
        }
    }

    #[test]
    fn a_fixture_repository_holds_one_commit_of_the_paths_named() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["in.txt", "out.txt"] {
            std::fs::write(dir.path().join(file), file).unwrap();
        }
        commit_fixture(dir.path(), &["in.txt"]);
        let read = |args: &[&str]| {
            let mut cmd = git_in(dir.path()).unwrap();
            cmd.args(args);
            let out = BoundedCommand::new(cmd).run().unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(read(&["rev-list", "--count", "HEAD"]), "1\n");
        assert_eq!(read(&["ls-tree", "-r", "--name-only", "HEAD"]), "in.txt\n");
    }
}
