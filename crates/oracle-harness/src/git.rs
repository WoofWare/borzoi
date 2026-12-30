//! Run Git in a fixture repository, even when a Git hook starts the test.
//!
//! For example, a pre-commit hook might run a test that sets up its own
//! repository. Use [`commit_fixture`] to create the test commit and [`git_in`]
//! to inspect it without touching the index of the repository that ran the hook.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::BoundedCommand;

/// List the environment variables that select a Git repository or worktree.
fn repository_env_vars() -> Result<Vec<String>, String> {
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

/// Prepare `git -C root` with repository-specific environment variables
/// cleared. Add the subcommand and its arguments before running it.
///
/// Returns an error if Git can't list its repository-specific variables.
pub fn git_in(root: &Path) -> Result<Command, String> {
    let mut cmd = Command::new("git");
    // Hooks inherit GIT_DIR, GIT_INDEX_FILE and similar settings.
    // They override -C and could redirect a commit into the caller's repo.
    for var in repository_env_vars()? {
        cmd.env_remove(var);
    }
    cmd.arg("-C").arg(root);
    Ok(cmd)
}

/// Initialise a repository in a fresh fixture directory and make one commit.
///
/// Pass paths relative to `root` as you would to `git add`. For example, if
/// the fixture contains `input.fs` and `output.fs`, pass `&["input.fs"]` to
/// leave `output.fs` untracked.
///
/// # Panics
///
/// Panics if a Git command fails.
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
    fn fixture_commit_includes_only_the_requested_paths() {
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
