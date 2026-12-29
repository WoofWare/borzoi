//! Check the results of a mutation test after the sandbox exits.
//!
//! The launcher calls `mutants-manifest SET OUT_DIR REPO`. Pass the set
//! name from `tools/mutants/sets.tsv`, the directory containing `run/`,
//! and the root of the checkout used for the run. The checkout must still
//! be at the tested commit with no uncommitted changes to tracked files.
//!
//! The tool reads `run-info.tsv`, `listed.txt` and `mutants.out/outcomes.json`
//! under `OUT_DIR/run/`. It checks that the run covered the declared set and
//! compares the results with `tools/mutants/manifests/SET.txt` in the tested
//! commit. Set `BORZOI_UPDATE_MANIFESTS=1` to write the new manifest to the
//! working tree instead.
//!
//! * Exit 0 means the manifest matched or the update succeeded.
//! * Exit 1 means the comparison or update failed.
//! * Exit 2 means the command or the run was invalid. For example, a failed
//!   baseline makes the mutation results unusable even during an update.
//!
//! See [`borzoi_oracle_harness::mutants`] for the checks on each result.

use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use borzoi_oracle_harness::git::git_in;
use borzoi_oracle_harness::manifest::{compare_described, compare_text, update_requested};
use borzoi_oracle_harness::mutants::{
    attach_sites, declared_sets, equivalence_files, manifest_items, parse_equivalents,
    parse_outcomes, scope_of, set_scope, tally,
};

/// Maximum size in bytes of any one artifact. A typical `outcomes.json`
/// uses a few kilobytes per mutant.
const ARTIFACT_LIMIT: u64 = 64 << 20;

/// Return the absolute path of `repo`. Reject a path inside the checkout
/// unless it names the root of the working tree.
fn repo_root(repo: &Path) -> Result<PathBuf, String> {
    let root = repo
        .canonicalize()
        .map_err(|e| format!("the repository {}: {e}", repo.display()))?;
    let mut cmd = git_in(&root)?;
    cmd.args(["rev-parse", "--show-toplevel"]);
    let out = borzoi_spawn::BoundedCommand::new(cmd)
        .run()
        .map_err(|e| format!("git rev-parse --show-toplevel: {e}"))?;
    let top = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let top = Path::new(&top).canonicalize().ok();
    if !out.status.success() || top.as_deref() != Some(root.as_path()) {
        return Err(format!(
            "{} is not the root of a Git checkout",
            root.display()
        ));
    }
    Ok(root)
}

/// Read a UTF-8 artifact under `base`. Reject symlinks along the relative
/// path and require a regular file of at most [`ARTIFACT_LIMIT`] bytes.
fn read_artifact(base: &Path, rel: &str) -> Result<String, String> {
    let mut at = base.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return Err(format!(
            "{rel:?} is not a plain relative path under {}",
            base.display()
        ));
    }
    let (file, dirs) = parts.split_last().expect("split yields one part");
    for dir in dirs {
        at.push(dir);
        let meta = std::fs::symlink_metadata(&at).map_err(|e| format!("{}: {e}", at.display()))?;
        if !meta.file_type().is_dir() {
            return Err(format!("{} is not a directory", at.display()));
        }
    }
    at.push(file);
    let refuse = |why: &str| Err(format!("{}: {why}", at.display()));
    let meta = std::fs::symlink_metadata(&at).map_err(|e| format!("{}: {e}", at.display()))?;
    if !meta.file_type().is_file() {
        return refuse("not a regular file");
    }
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&at)
        .map_err(|e| format!("open {}: {e}", at.display()))?;
    let open_meta = f.metadata().map_err(|e| format!("{}: {e}", at.display()))?;
    if !open_meta.file_type().is_file() {
        return refuse("not a regular file");
    }
    if open_meta.len() > ARTIFACT_LIMIT {
        return refuse("larger than the artifact limit");
    }
    let mut bytes = Vec::new();
    f.take(ARTIFACT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read {}: {e}", at.display()))?;
    if bytes.len() as u64 > ARTIFACT_LIMIT {
        return refuse("larger than the artifact limit");
    }
    String::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8", at.display()))
}

/// Check that `HEAD` is the tested commit and that tracked files are clean.
fn check_tested_commit(root: &Path, commit: &str) -> Result<(), String> {
    let git = |args: &[&str]| -> Result<String, String> {
        let mut cmd = git_in(root)?;
        cmd.args(args);
        let out = borzoi_spawn::BoundedCommand::new(cmd)
            .run()
            .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
        if !out.status.success() {
            return Err(format!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let head = git(&["rev-parse", "HEAD"])?;
    if head != commit {
        return Err(format!(
            "the run tested commit {commit}, but the checkout is at {head}. \
             Check the run from a clean checkout of {commit}"
        ));
    }
    if !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
        return Err(format!(
            "the checkout has uncommitted changes to tracked files. \
             Check the run from a clean checkout of {commit}"
        ));
    }
    Ok(())
}

/// The set and commit recorded by `tools/mutants/inner.sh` in `run-info.tsv`.
struct RunInfo {
    set: String,
    commit: String,
    package: String,
    files: String,
    skips: Vec<(String, String)>,
}

fn parse_run_info(text: &str) -> Result<RunInfo, String> {
    let (mut set, mut commit, mut package, mut files) = (None, None, None, None);
    let mut skips = Vec::new();
    // Each field but `skip` comes once: a second, perhaps different, value
    // would leave the run's identity ambiguous.
    let once = |slot: &mut Option<String>, key: &str, v: &str| -> Result<(), String> {
        if slot.replace(v.to_string()).is_some() {
            return Err(format!("run-info.tsv: {key} appears twice"));
        }
        Ok(())
    };
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["set", v] => once(&mut set, "set", v)?,
            ["commit", v] => once(&mut commit, "commit", v)?,
            ["package", v] => once(&mut package, "package", v)?,
            ["files", v] => once(&mut files, "files", v)?,
            ["skip", filter, reason] => skips.push((filter.to_string(), reason.to_string())),
            _ => return Err(format!("run-info.tsv: unexpected line {line:?}")),
        }
    }
    let need = |v: Option<String>, k: &str| v.ok_or_else(|| format!("run-info.tsv: no {k}"));
    Ok(RunInfo {
        set: need(set, "set")?,
        commit: need(commit, "commit")?,
        package: need(package, "package")?,
        files: need(files, "files")?,
        skips,
    })
}

/// Check that the set name can be used as a single path component.
/// Keep this in sync with `mutants_set_name_ok` in `tools/mutants/sets.sh`.
fn is_valid_set_name(set: &str) -> bool {
    let mut chars = set.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Validate the run, then compare or update the manifest. The outer error
/// indicates an invalid run. The inner error reports a failed comparison
/// or update.
fn run(set: &str, out_dir: &Path, repo: &Path) -> Result<Result<(), String>, String> {
    if !is_valid_set_name(set) {
        return Err(format!("{set:?} is not a set name"));
    }
    let info = parse_run_info(&read_artifact(out_dir, "run/run-info.tsv")?)?;
    if info.set != set {
        return Err(format!(
            "{} is a run of set {:?}, not {set:?}",
            out_dir.display(),
            info.set
        ));
    }
    let root = repo_root(repo)?;
    check_tested_commit(&root, &info.commit)?;
    // Read all repository inputs from the tested commit. Git can report a
    // clean worktree even if a file marked --assume-unchanged differs.
    let committed = |rel: &str| -> Result<String, String> {
        read_committed(&root, &info.commit, rel)?.ok_or_else(|| {
            format!(
                "commit {} has no regular file {rel} of at most {ARTIFACT_LIMIT} bytes",
                info.commit
            )
        })
    };
    let sets_tsv = committed("tools/mutants/sets.tsv")?;
    let scope = scope_of(&info.package, &info.files, &info.skips);
    match set_scope(&sets_tsv, set) {
        None => return Err(format!("sets.tsv declares no set {set:?}")),
        Some(declared) if declared != scope => {
            return Err(format!(
                "the run covered {scope:?}, but sets.tsv specifies {declared:?}. \
                 Run the set again"
            ));
        }
        Some(_) => {}
    }
    let mut outcomes = parse_outcomes(&read_artifact(out_dir, "run/mutants.out/outcomes.json")?)?;
    let equivalents = parse_equivalents(&committed("tools/mutants/equivalent.tsv")?)?;
    // Only equivalence rows need source locations. Read each file once.
    let mut sources = std::collections::BTreeMap::new();
    for file in equivalence_files(set, &equivalents) {
        sources.insert(file, committed(file)?);
    }
    attach_sites(&mut outcomes.mutants, &sources);
    // At most one name per graded mutant: more already fails the comparison,
    // and stopping there keeps a malformed list from costing the host more.
    let listed_text = read_artifact(out_dir, "run/listed.txt")?;
    let mut listed: Vec<String> = Vec::new();
    for line in listed_text.lines().filter(|l| !l.is_empty()) {
        if listed.len() == outcomes.mutants.len() {
            return Err(format!(
                "listed.txt names more mutants than the run graded ({})",
                outcomes.mutants.len()
            ));
        }
        listed.push(line.to_string());
    }
    let declared = declared_sets(&sets_tsv);
    let manifest = manifest_items(set, &outcomes, &listed, &scope, &declared, &equivalents)
        .map_err(|e| e.to_string())?;

    let counts = tally(&manifest)
        .iter()
        .map(|(name, n)| format!("{n} {name}"))
        .collect::<Vec<_>>()
        .join(", ");
    eprintln!(
        "mutants-manifest: set {set} at commit {}: {} mutants; {counts}",
        info.commit,
        outcomes.mutants.len()
    );
    // The merge driver treats the header as one value. Keep the commit
    // and counts in the report so independent updates can merge.
    let description = format!(
        "Mutation set {set}: one `caught`, `missed`, `timeout`, `unviable` or\n\
         `equivalent: <reason>` line per mutant, and the run's `scope:` lines.\n\
         Tests its mutants never face: doctests (`tools/mutants/inner.sh` passes\n\
         `--tests`), every #[ignore]d test, and the `scope: skip` filters."
    );
    let rel = format!("tools/mutants/manifests/{set}.txt");
    let path = root.join(&rel);
    let regenerate = format!("BORZOI_UPDATE_MANIFESTS=1 tools/mutants/run.sh {set}");
    if !update_requested() {
        // A local untracked file must never count as the committed manifest.
        let origin = format!("{rel} at {}", info.commit);
        return Ok(match read_committed(&root, &info.commit, &rel)? {
            Some(text) => compare_text(&text, &origin, &manifest, &regenerate),
            None => Err(format!(
                "commit {} has no manifest for {set} at {rel}. To regenerate it, run\n  {regenerate}",
                info.commit
            )),
        });
    }
    check_update_destination(&path)?;
    Ok(compare_described(
        &path,
        &manifest,
        &description,
        &regenerate,
        true,
    ))
}

/// Allow a new file or a regular file with a single name. Writing through
/// a hard link would also overwrite the file under its other names.
fn check_update_destination(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => Err(format!(
            "{} exists and is not a regular file",
            path.display()
        )),
        Ok(meta) if meta.nlink() > 1 => Err(format!(
            "{} has {} hard links. Updating it would overwrite all of them",
            path.display(),
            meta.nlink()
        )),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Read `rel` from `commit`. Return `None` if it doesn't identify a single
/// regular file. Return an error if the file is too large or isn't UTF-8.
fn read_committed(root: &Path, commit: &str, rel: &str) -> Result<Option<String>, String> {
    let git = |args: &[&str]| -> Result<(bool, Vec<u8>), String> {
        let mut cmd = git_in(root)?;
        cmd.args(args);
        let out = borzoi_spawn::BoundedCommand::new(cmd)
            .run()
            .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
        Ok((out.status.success(), out.stdout))
    };
    let (ok, listing) = git(&["ls-tree", "-z", commit, "--", rel])?;
    if !ok {
        return Err(format!("git ls-tree {commit}: failed"));
    }
    // `<mode> <type> <object>\t<path>\0`: exactly one entry, for exactly `rel`.
    let entries: Vec<&[u8]> = listing
        .split(|b| *b == 0)
        .filter(|e| !e.is_empty())
        .collect();
    let [entry] = entries.as_slice() else {
        return Ok(None);
    };
    let entry = String::from_utf8_lossy(entry);
    let Some((meta, path)) = entry.split_once('\t') else {
        return Ok(None);
    };
    let fields: Vec<&str> = meta.split(' ').collect();
    let [mode, "blob", object] = fields.as_slice() else {
        return Ok(None);
    };
    if path != rel || !matches!(*mode, "100644" | "100755") {
        return Ok(None);
    }
    let (ok, size) = git(&["cat-file", "-s", object])?;
    let size: u64 = String::from_utf8_lossy(&size)
        .trim()
        .parse()
        .unwrap_or(u64::MAX);
    if !ok || size > ARTIFACT_LIMIT {
        return Err(format!("{rel} at {commit} is over {ARTIFACT_LIMIT} bytes"));
    }
    let (ok, bytes) = git(&["cat-file", "blob", object])?;
    if !ok {
        return Err(format!("git cat-file blob {object}: failed"));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| format!("{rel} at {commit} is not UTF-8"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [set, out_dir, repo] = args.as_slice() else {
        eprintln!("usage: mutants-manifest SET OUT_DIR REPO");
        return ExitCode::from(2);
    };
    match run(set, Path::new(out_dir), Path::new(repo)) {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(moved)) => {
            eprintln!("mutants-manifest: {moved}");
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("mutants-manifest: set {set}: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_the_run_info_written_by_inner_sh() {
        let info = parse_run_info(
            "set\ts\ncommit\tabc\npackage\tp\nfiles\ta.rs b/*.rs\n\
             skip\tnet_\treaches nuget.org\n",
        )
        .unwrap();
        assert_eq!(
            (
                info.set.as_str(),
                info.commit.as_str(),
                info.package.as_str(),
                info.files.as_str()
            ),
            ("s", "abc", "p", "a.rs b/*.rs")
        );
        assert_eq!(
            info.skips,
            vec![("net_".to_string(), "reaches nuget.org".to_string())]
        );
    }

    #[test]
    fn updates_require_a_new_file_or_a_regular_file_with_one_name() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        assert!(check_update_destination(&base.join("new.txt")).is_ok());
        std::fs::write(base.join("regular.txt"), "x").unwrap();
        assert!(check_update_destination(&base.join("regular.txt")).is_ok());
        std::os::unix::fs::symlink(base.join("regular.txt"), base.join("link.txt")).unwrap();
        assert!(check_update_destination(&base.join("link.txt")).is_err());
        let fifo = base.join("fifo.txt");
        let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(check_update_destination(&fifo).is_err());
        std::fs::create_dir(base.join("dir.txt")).unwrap();
        assert!(check_update_destination(&base.join("dir.txt")).is_err());
        std::fs::write(base.join("other.txt"), "y").unwrap();
        std::fs::hard_link(base.join("other.txt"), base.join("hard.txt")).unwrap();
        assert!(check_update_destination(&base.join("hard.txt")).is_err());
    }

    #[test]
    fn set_names_are_one_plain_path_component() {
        for ok in ["a", "nuget-regular-file", "0x"] {
            assert!(is_valid_set_name(ok), "{ok}");
        }
        for bad in ["", "../a", "a/b", ".", "..", "-a", "A", "a b", "a.b"] {
            assert!(!is_valid_set_name(bad), "{bad}");
        }
    }

    #[test]
    fn run_info_rejects_duplicate_fields() {
        for key in ["set", "commit", "package", "files"] {
            let text = format!("set\ts\ncommit\tabc\npackage\tp\nfiles\ta.rs\n{key}\tother\n");
            assert!(
                parse_run_info(&text).err().unwrap().contains("twice"),
                "{key}"
            );
        }
        let skips = "set\ts\ncommit\tabc\npackage\tp\nfiles\ta.rs\n\
                     skip\tx\twhy\nskip\ty\twhy\n";
        assert_eq!(parse_run_info(skips).unwrap().skips.len(), 2);
    }

    #[test]
    fn refuses_unknown_lines_and_missing_fields() {
        assert!(parse_run_info("set\ts\nbogus\tx\n").is_err());
        let missing = parse_run_info("set\ts\ncommit\tabc\nfiles\ta.rs\n");
        assert!(missing.err().unwrap().contains("package"));
    }

    #[test]
    fn comparison_requires_a_clean_checkout_of_the_tested_commit() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let git = |args: &[&str]| {
            let mut cmd = git_in(repo).unwrap();
            cmd.args(["-c", "user.name=t", "-c", "user.email=t@t", "-c"])
                .arg("commit.gpgsign=false")
                .args(args);
            let out = borzoi_spawn::BoundedCommand::new(cmd).run().unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-q"]);
        std::fs::write(repo.join("f"), "1").unwrap();
        git(&["add", "f"]);
        git(&["commit", "-q", "-m", "one"]);
        let first = git(&["rev-parse", "HEAD"]);
        // The checkout is named by its root, and only by its root.
        let canonical = repo.canonicalize().unwrap();
        assert_eq!(repo_root(repo), Ok(canonical.clone()));
        std::fs::create_dir(repo.join("sub")).unwrap();
        assert!(repo_root(&repo.join("sub")).is_err());
        assert!(repo_root(&repo.join("absent")).is_err());
        assert_eq!(check_tested_commit(repo, &first), Ok(()));
        std::fs::write(repo.join("f"), "2").unwrap();
        assert!(
            check_tested_commit(repo, &first)
                .unwrap_err()
                .contains("uncommitted")
        );
        git(&["commit", "-q", "-am", "two"]);
        assert!(
            check_tested_commit(repo, &first)
                .unwrap_err()
                .contains("clean checkout")
        );
        // An untracked file is not part of what the run graded.
        let second = git(&["rev-parse", "HEAD"]);
        std::fs::write(repo.join("untracked"), "").unwrap();
        assert_eq!(check_tested_commit(repo, &second), Ok(()));
        // Only a regular file in the commit can serve as the manifest.
        assert_eq!(read_committed(repo, &second, "untracked"), Ok(None));
        assert_eq!(read_committed(repo, &second, "f"), Ok(Some("2".into())));
        assert_eq!(read_committed(repo, &first, "f"), Ok(Some("1".into())));
        std::os::unix::fs::symlink("untracked", repo.join("link")).unwrap();
        git(&["add", "link"]);
        git(&["commit", "-q", "-m", "link"]);
        let third = git(&["rev-parse", "HEAD"]);
        assert_eq!(read_committed(repo, &third, "link"), Ok(None));
        assert_eq!(read_committed(repo, &third, "absent"), Ok(None));
        // Bytes Git was told not to look at are not the commit's.
        git(&["update-index", "--assume-unchanged", "f"]);
        std::fs::write(repo.join("f"), "edited").unwrap();
        assert_eq!(check_tested_commit(repo, &third), Ok(()));
        assert_eq!(read_committed(repo, &third, "f"), Ok(Some("2".into())));
    }

    #[test]
    fn artifacts_are_bounded_regular_files_behind_real_directories() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        std::fs::create_dir(base.join("out")).unwrap();
        std::fs::write(base.join("out/ok.txt"), "fine").unwrap();
        assert_eq!(read_artifact(base, "out/ok.txt").unwrap(), "fine");

        std::os::unix::fs::symlink(base.join("out/ok.txt"), base.join("out/link.txt")).unwrap();
        assert!(read_artifact(base, "out/link.txt").is_err());

        std::os::unix::fs::symlink(base.join("out"), base.join("linked")).unwrap();
        assert!(read_artifact(base, "linked/ok.txt").is_err());

        let fifo = base.join("out/fifo");
        let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(read_artifact(base, "out/fifo").is_err());

        let big = std::fs::File::create(base.join("out/big")).unwrap();
        big.set_len(ARTIFACT_LIMIT + 1).unwrap();
        assert!(read_artifact(base, "out/big").is_err());

        std::fs::write(base.join("out/bytes"), [0xff, 0xfe]).unwrap();
        assert!(read_artifact(base, "out/bytes").is_err());

        // Paths that would leave `base`, or name it oddly, are refused before
        // any read.
        for rel in [
            "../out/ok.txt",
            "out/../out/ok.txt",
            "/etc/hosts",
            "out//ok.txt",
            "./out/ok.txt",
        ] {
            assert!(read_artifact(base, rel).is_err(), "{rel}");
        }
    }
}
