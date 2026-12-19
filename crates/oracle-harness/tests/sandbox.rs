//! The sandbox a cached oracle runs in (`borzoi_oracle_harness::sandbox`),
//! held to its policy's model and to the facts about macOS's sandbox the model
//! rests on.
//!
//! Every confined process here is a system program (`/bin/cat`, `/bin/test`,
//! `/bin/sh`), so what it touches is known: `cat` reads the file it is given,
//! `test -e` reads that path's metadata and nothing else.

#[cfg(not(target_os = "macos"))]
#[test]
fn the_sandbox_is_refused_off_macos() {
    use borzoi_oracle_harness::sandbox::{Policy, Sandbox, SandboxError};
    assert!(matches!(
        Sandbox::new(Policy::new(), Vec::new()),
        Err(SandboxError::Unavailable)
    ));
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::OsString;
    use std::os::unix::process::ExitStatusExt;
    use std::path::{Path, PathBuf};
    use std::process::Output;
    use std::time::Duration;

    use borzoi_oracle_harness::sandbox::{
        self, Access, Policy, PolicyError, Sandbox, SandboxError,
    };
    use borzoi_oracle_harness::{BatchFailure, default_timeout};
    use proptest::prelude::*;

    /// What the confined system programs themselves need: the system's
    /// libraries and the programs, `/bin/sh`'s choice of shell, and the
    /// device files.
    fn base() -> Policy {
        let mut policy = Policy::new()
            .tree("/System")
            .and_then(|p| p.tree("/usr"))
            .and_then(|p| p.tree("/dev"))
            .and_then(|p| p.file("/"))
            .and_then(|p| p.file("/bin"))
            .and_then(|p| p.file("/private/var/select/sh"))
            .expect("the base policy's system paths");
        for program in [
            "/bin/sh",
            "/bin/bash",
            "/bin/cat",
            "/bin/test",
            "/bin/pwd",
            "/usr/bin/env",
        ] {
            policy = policy.program(program).expect("a system program");
        }
        policy.carve_out_firmlinks().expect("the firmlinks")
    }

    /// Run `program args` in a fresh sandbox under `policy`.
    fn run(policy: Policy, program: &str, args: &[&str]) -> Output {
        Sandbox::new(policy, Vec::new())
            .expect("a sandbox")
            .run(Path::new(program), args, default_timeout())
            .expect("the sandboxed program ran")
    }

    fn killed(out: &Output) -> bool {
        out.status.signal() == Some(libc::SIGKILL)
    }

    fn canonical_tempdir() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = sandbox::judged(dir.path()).expect("a judged spelling");
        (dir, path)
    }

    /// The tree the generated policies speak of, made once: each node by its
    /// path relative to the root, directories first.
    struct Tree {
        _dir: tempfile::TempDir,
        root: PathBuf,
        dirs: Vec<PathBuf>,
        files: Vec<PathBuf>,
    }

    /// A tree of directories and files, each file holding its own path,
    /// removed when dropped.
    fn tree() -> Tree {
        let (dir, root) = canonical_tempdir();
        let dirs: Vec<PathBuf> = ["a", "a/b", "c"].iter().map(|d| root.join(d)).collect();
        let files: Vec<PathBuf> = ["a/b/f", "a/g", "c/h", "i"]
            .iter()
            .map(|f| root.join(f))
            .collect();
        for d in &dirs {
            std::fs::create_dir_all(d).expect("a directory");
        }
        for f in &files {
            std::fs::write(f, f.to_string_lossy().as_bytes()).expect("a file");
        }
        let mut all_dirs = vec![root.clone()];
        all_dirs.extend(dirs);
        Tree {
            _dir: dir,
            root,
            dirs: all_dirs,
            files,
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Entry {
        Tree,
        File,
        Stat,
        CarveOut,
    }

    fn any_entry() -> impl Strategy<Value = Option<Entry>> {
        prop_oneof![
            Just(None),
            Just(Some(Entry::Tree)),
            Just(Some(Entry::File)),
            Just(Some(Entry::Stat)),
            Just(Some(Entry::CarveOut)),
        ]
    }

    fn point_entry() -> impl Strategy<Value = Option<Entry>> {
        prop_oneof![Just(None), Just(Some(Entry::File)), Just(Some(Entry::Stat)),]
    }

    fn with_entry(policy: Policy, path: &Path, entry: Option<Entry>) -> Policy {
        match entry {
            None => policy,
            Some(Entry::Tree) => policy.tree(path).expect("a tree"),
            Some(Entry::File) => policy.file(path).expect("a file"),
            Some(Entry::Stat) => policy.stat(path).expect("a stat"),
            Some(Entry::CarveOut) => policy.carve_out(path).expect("a carve-out"),
        }
    }

    /// For a policy over the tree's nodes and any one access to a node, the
    /// real sandbox kills the program making it exactly when the model
    /// withholds it, and otherwise the access succeeds. One tree serves
    /// every case.
    #[test]
    fn the_sandbox_decides_as_the_model_does() {
        let t = tree();
        let cases = (
            proptest::collection::vec((any_entry(), any_entry()), 4),
            proptest::collection::vec((any_entry(), point_entry()), 4),
            any::<bool>(),
            0usize..4,
            any::<bool>(),
        );
        let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
            cases: 96,
            ..ProptestConfig::default()
        });
        let result = runner.run(
            &cases,
            |(dir_entries, file_entries, probe_file, index, read)| {
                let mut policy = base();
                // Two entries a node, so a grant and a carve-out can meet at
                // one depth.
                for (d, (e1, e2)) in t.dirs.iter().zip(&dir_entries) {
                    policy = with_entry(with_entry(policy, d, *e1), d, *e2);
                }
                for (f, (e1, e2)) in t.files.iter().zip(&file_entries) {
                    policy = with_entry(with_entry(policy, f, *e1), f, *e2);
                }
                let (path, access) = if probe_file {
                    let f = &t.files[index];
                    (f, if read { Access::Read } else { Access::Stat })
                } else {
                    (&t.dirs[index], Access::Stat)
                };
                let expected = policy.permits(path, access);
                let path_text = path.to_str().expect("UTF-8");
                let out = match access {
                    Access::Read => run(policy, "/bin/cat", &[path_text]),
                    Access::Stat => run(policy, "/bin/test", &["-e", path_text]),
                };
                if expected {
                    prop_assert!(
                        out.status.success(),
                        "{access:?} {path:?} permitted, yet {:?}",
                        out.status
                    );
                    if access == Access::Read {
                        prop_assert_eq!(out.stdout, path_text.as_bytes());
                    }
                } else {
                    prop_assert!(
                        killed(&out),
                        "{access:?} {path:?} withheld, yet {:?}",
                        out.status
                    );
                }
                Ok(())
            },
        );
        if let Err(e) = result {
            panic!("{e}");
        }
    }

    /// The model's own cases the generated policies might miss: depth decides,
    /// a grant beats a carve-out at its own depth, and a stat grants no read.
    #[test]
    fn the_model_lets_the_deepest_entry_decide() {
        let t = tree();
        let a = t.root.join("a");
        let b = t.root.join("a/b");
        let f = t.root.join("a/b/f");
        let g = t.root.join("a/g");
        let policy = Policy::new()
            .tree(&t.root)
            .and_then(|p| p.carve_out(&a))
            .and_then(|p| p.tree(&b))
            .and_then(|p| p.stat(&g))
            .expect("a policy");
        assert!(policy.permits(&t.root.join("i"), Access::Read));
        assert!(!policy.permits(&a, Access::Stat));
        assert!(policy.permits(&f, Access::Read));
        assert!(policy.permits(&g, Access::Stat));
        assert!(!policy.permits(&g, Access::Read));
        let tie = Policy::new()
            .carve_out(&a)
            .and_then(|p| p.tree(&a))
            .expect("a policy");
        assert!(tie.permits(&g, Access::Read));
        assert!(!Policy::new().permits(&t.root, Access::Stat));
    }

    /// The sandbox judges a link by its node and by its target, each as the
    /// path it is.
    #[test]
    fn a_link_needs_its_node_and_its_target() {
        let (_dir, root) = canonical_tempdir();
        let inside = root.join("inside");
        let outside = root.join("outside");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(inside.join("f"), "in").unwrap();
        std::fs::write(outside.join("f"), "out").unwrap();
        std::os::unix::fs::symlink(outside.join("f"), inside.join("to-outside")).unwrap();
        std::os::unix::fs::symlink(&inside, outside.join("to-inside")).unwrap();
        let policy = || base().tree(&inside).expect("a tree");
        let through = |p: PathBuf| p.to_str().unwrap().to_owned();

        let out = run(policy(), "/bin/cat", &[&through(inside.join("f"))]);
        assert_eq!(out.stdout, b"in");
        // The node is granted, its target is not.
        assert!(killed(&run(
            policy(),
            "/bin/cat",
            &[&through(inside.join("to-outside"))]
        )));
        // The target is granted, the node is not.
        assert!(killed(&run(
            policy(),
            "/bin/cat",
            &[&through(outside.join("to-inside/f"))]
        )));
    }

    /// A firmlinked or recased spelling is judged as the path it names, so
    /// a carve-out holds however the path is spelt, and a grant too.
    #[test]
    fn a_firmlinked_or_recased_spelling_is_judged_as_the_path_it_names() {
        let t = tree();
        let file = t.root.join("i");
        let data = format!("/System/Volumes/Data{}", file.display());
        let recased = t.root.join("I");
        let granted = || base().file(&file).expect("a file");
        let mut aliases = vec![data];
        // On a case-sensitive volume `I` is another, absent name.
        if recased.exists() {
            aliases.push(recased.to_str().unwrap().to_owned());
        }
        for alias in &aliases {
            assert_eq!(
                run(granted(), "/bin/cat", &[alias]).stdout,
                file.to_str().unwrap().as_bytes(),
                "{alias}"
            );
            assert!(killed(&run(base(), "/bin/cat", &[alias])), "{alias}");
        }
        assert!(killed(&run(
            base(),
            "/bin/test",
            &["-e", "/System/Volumes/Data/usr/local"]
        )));
        assert!(killed(&run(base(), "/bin/test", &["-e", "/usr/local"])));
    }

    /// A path that does not exist is not judged: probing it answers that it
    /// does not exist, and once it exists the same probe kills.
    #[test]
    fn an_absent_path_is_unjudged_until_it_exists() {
        let (_dir, root) = canonical_tempdir();
        let path = root.join("later");
        let text = path.to_str().unwrap();
        let policy = || base().program("/usr/bin/stat").expect("a program");
        let out = run(policy(), "/usr/bin/stat", &[text]);
        assert_eq!(out.status.code(), Some(1), "absent, unjudged: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("No such file or directory"),
            "absent, not ENOENT: {out:?}"
        );
        std::fs::write(&path, "now").unwrap();
        assert!(killed(&run(policy(), "/usr/bin/stat", &[text])));
    }

    /// A carve-out written while its path does not exist withholds the path
    /// once it appears, under a tree the policy grants: the sandbox matches
    /// the rule's spelling, not a file it found when the profile was made.
    /// [`Policy::carve_out_firmlinks`] rests on this for an absent firmlink;
    /// the rule is written by hand here, as that is the one path to it.
    #[test]
    fn a_carve_out_of_an_absent_path_withholds_it_once_it_exists() {
        let (_dir, root) = canonical_tempdir();
        let later = root.join("later");
        let mut profile = base().tree(&root).expect("a tree").profile();
        profile.push_str(&format!(
            "(deny file-read* (with send-signal SIGKILL) (subpath \"{}\"))\n",
            later.display()
        ));
        std::fs::write(root.join("now"), "now").expect("a file");
        let script =
            r#"cat now >/dev/null && echo read-now; printf x > later; cat later; echo "after-$?""#;
        let mut command = std::process::Command::new("/usr/bin/sandbox-exec");
        command
            .arg("-p")
            .arg(profile)
            .args(["/bin/sh", "-c", script])
            .env_clear()
            .current_dir(&root);
        let out = borzoi_oracle_harness::BoundedCommand::new(command)
            .timeout(default_timeout())
            .run()
            .expect("ran");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"read-now\nafter-137\n", "{out:?}");
    }

    /// The kill is of the process that reads: a shell that runs a killed
    /// `cat` goes on.
    #[test]
    fn a_kill_in_a_child_can_be_absorbed_by_its_parent() {
        let t = tree();
        let script = format!(
            "/bin/cat {}; echo went-on-after-$?",
            t.root.join("i").display()
        );
        let out = run(base(), "/bin/sh", &["-c", &script]);
        assert!(out.status.success(), "{:?}", out.status);
        // 137: the shell's report of a child killed by signal 9.
        assert_eq!(out.stdout, b"went-on-after-137\n");
    }

    /// Starting a program the policy does not name kills the process that
    /// tries, though the policy lets it read the program; the sandbox refuses
    /// to start one itself, unstarted.
    #[test]
    fn a_program_outside_the_policy_is_not_started() {
        let readable = || base().file("/bin/echo").expect("a file");
        let read = run(readable(), "/bin/cat", &["/bin/echo"]);
        assert!(read.status.success() && !read.stdout.is_empty(), "{read:?}");
        let out = run(readable(), "/bin/sh", &["-c", "exec /bin/echo hi"]);
        assert!(killed(&out), "{:?}", out.status);
        let mut sandbox = Sandbox::new(base(), Vec::new()).expect("a sandbox");
        assert!(matches!(
            sandbox.run(Path::new("/bin/echo"), &["hi"], default_timeout()),
            Err(SandboxError::NotAProgram(_))
        ));
    }

    /// A resident child that reads outside its policy dies, and its driver
    /// says so rather than waiting out its budget.
    #[test]
    fn a_resident_child_that_reads_outside_dies_loudly() {
        let t = tree();
        let granted = t.root.join("i");
        let withheld = t.root.join("c/h");
        let policy = base().file(&granted).expect("a file");
        let sandbox = Sandbox::new(policy, Vec::new()).expect("a sandbox");
        let reader = r#"while IFS= read -r path; do IFS= read -r line < "$path"; printf '%s\n' "$line"; done"#;
        let mut child = sandbox
            .batch_child(
                Path::new("/bin/sh"),
                &["-c", reader],
                "sandboxed reader",
                Duration::from_secs(30),
                1,
            )
            .expect("a driver");
        let answer = child.request(granted.to_str().unwrap());
        assert_eq!(answer.trim_end(), granted.to_str().unwrap());
        assert!(matches!(
            child.try_request(withheld.to_str().unwrap()),
            Err(BatchFailure::Crashed)
        ));
    }

    /// The variable naming the directory whose files
    /// [`stdio_child`] puts on its own standard streams.
    const STDIO_DIR: &str = "BORZOI_SANDBOX_STDIO_DIR";

    /// A sandboxed child inherits none of its parent's standard streams: they
    /// are often files the policy does not cover (a test run's output sent to
    /// a log), and the sandbox kills a child that so much as inspects one.
    /// Run in a child copy of this binary whose stdin, stdout and stderr are
    /// files outside the policy, through a driver, whose child's stderr
    /// reaches this process's, and through [`Sandbox::run`].
    #[test]
    fn a_child_inherits_no_standard_stream_of_its_parent() {
        let (_dir, path) = canonical_tempdir();
        let outcome = borzoi_oracle_harness::stack_probe::run_case(
            "macos::stdio_child",
            STDIO_DIR,
            path.to_str().unwrap(),
        );
        assert_eq!(
            outcome,
            borzoi_oracle_harness::stack_probe::Outcome::Survived("ok".to_owned())
        );
    }

    /// The child copy's half of
    /// [`a_child_inherits_no_standard_stream_of_its_parent`].
    #[test]
    #[ignore = "child-process entry for a_child_inherits_no_standard_stream_of_its_parent"]
    fn stdio_child() {
        use std::os::fd::AsRawFd;
        let Some(dir) = borzoi_oracle_harness::stack_probe::requested_case(STDIO_DIR) else {
            return;
        };
        let dir = PathBuf::from(dir);
        // SAFETY: duplicating a standard stream this process holds open.
        let saved = unsafe { libc::dup(1) };
        assert!(saved >= 0, "dup stdout");
        // Opened as a shell's redirections open them: a descriptor that may
        // not read is one the sandbox judges by its file's path.
        std::fs::write(dir.join("in"), "").expect("the stdin file");
        let files = [
            std::fs::File::open(dir.join("in")).expect("the stdin file"),
            std::fs::File::create(dir.join("out")).expect("the stdout file"),
            std::fs::File::create(dir.join("err")).expect("the stderr file"),
        ];
        for (fd, file) in files.iter().enumerate() {
            // SAFETY: both descriptors are open; `fd` is a standard stream.
            let fd = i32::try_from(fd).expect("a standard stream");
            assert!(unsafe { libc::dup2(file.as_raw_fd(), fd) } == fd);
        }
        let result = std::panic::catch_unwind(|| {
            let t = tree();
            let granted = t.root.join("i");
            let policy = base().file(&granted).expect("a file");
            let reader = r#"while IFS= read -r path; do IFS= read -r line < "$path"; printf '%s\n' "$line"; printf 'err:%s\n' "$line" >&2; done"#;
            let mut child = Sandbox::new(policy.clone(), Vec::new())
                .expect("a sandbox")
                .batch_child(
                    Path::new("/bin/sh"),
                    &["-c", reader],
                    "sandboxed reader",
                    Duration::from_secs(30),
                    1,
                )
                .expect("a driver");
            let answer = child.request(granted.to_str().unwrap());
            assert_eq!(answer.trim_end(), granted.to_str().unwrap());
            // What the child wrote to stderr reaches this process's own,
            // once the copying thread has read it.
            let want = format!("err:{}\n", granted.display());
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while !std::fs::read_to_string(dir.join("err"))
                .expect("the stderr file")
                .contains(&want)
            {
                assert!(
                    std::time::Instant::now() < deadline,
                    "{want:?} never reached stderr"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            let script = r#"IFS= read -r line < "$1"; printf 'out:%s\n' "$line"; printf 'err:%s\n' "$line" >&2"#;
            let out = Sandbox::new(policy, Vec::new())
                .expect("a sandbox")
                .run(
                    Path::new("/bin/sh"),
                    &["-c", script, "sh", granted.to_str().unwrap()],
                    default_timeout(),
                )
                .expect("ran");
            assert!(out.status.success(), "sh: {out:?}");
            assert_eq!(
                out.stdout,
                format!("out:{}\n", granted.display()).as_bytes()
            );
            assert_eq!(out.stderr, want.as_bytes());
        });
        // SAFETY: `saved` is the stdout this process started with.
        assert!(unsafe { libc::dup2(saved, 1) } == 1);
        borzoi_oracle_harness::stack_probe::report(&facts(result));
    }

    /// A child copy's case, as one line: `ok`, or why it panicked.
    fn facts(result: std::thread::Result<()>) -> String {
        match result {
            Ok(()) => "ok".to_owned(),
            Err(panic) => format!(
                "{:?}",
                panic
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied())
            )
            .replace('\n', " "),
        }
    }

    /// The variable that asks for [`broken_stderr_child`].
    const BROKEN_STDERR: &str = "BORZOI_SANDBOX_BROKEN_STDERR";

    /// A resident child whose stderr this process can no longer write
    /// anywhere still answers: what it writes there is drained and dropped,
    /// so a lost diagnostic never costs an answer. Run in a child copy of
    /// this binary whose stderr is a pipe no one reads.
    #[test]
    fn a_child_answers_when_its_stderr_has_nowhere_to_go() {
        let outcome = borzoi_oracle_harness::stack_probe::run_case(
            "macos::broken_stderr_child",
            BROKEN_STDERR,
            "1",
        );
        assert_eq!(
            outcome,
            borzoi_oracle_harness::stack_probe::Outcome::Survived("ok".to_owned())
        );
    }

    /// The child copy's half of
    /// [`a_child_answers_when_its_stderr_has_nowhere_to_go`].
    #[test]
    #[ignore = "child-process entry for a_child_answers_when_its_stderr_has_nowhere_to_go"]
    fn broken_stderr_child() {
        if borzoi_oracle_harness::stack_probe::requested_case(BROKEN_STDERR).is_none() {
            return;
        }
        let mut ends = [0; 2];
        // SAFETY: `ends` has room for the two descriptors `pipe` writes.
        assert!(unsafe { libc::pipe(ends.as_mut_ptr()) } == 0, "a pipe");
        // SAFETY: both ends are this process's own; with the read end closed,
        // a write to stderr fails (`EPIPE`, as Rust ignores `SIGPIPE`).
        unsafe {
            assert!(libc::close(ends[0]) == 0);
            assert!(libc::dup2(ends[1], 2) == 2);
            assert!(libc::close(ends[1]) == 0);
        }
        let result = std::panic::catch_unwind(|| {
            let t = tree();
            let granted = t.root.join("i");
            let policy = base().file(&granted).expect("a file");
            // Stderr first, so that a child whose stderr is no longer read
            // dies before it answers.
            let reader = r#"while IFS= read -r path; do IFS= read -r line < "$path"; printf 'err:%s\n' "$line" >&2; printf '%s\n' "$line"; done"#;
            let mut child = Sandbox::new(policy, Vec::new())
                .expect("a sandbox")
                .batch_child(
                    Path::new("/bin/sh"),
                    &["-c", reader],
                    "sandboxed reader",
                    Duration::from_secs(30),
                    1,
                )
                .expect("a driver");
            for n in 0..20 {
                let answer = child
                    .try_request(granted.to_str().unwrap())
                    .unwrap_or_else(|e| panic!("request {n}: {e}"));
                assert_eq!(answer.trim_end(), granted.to_str().unwrap(), "request {n}");
            }
        });
        borzoi_oracle_harness::stack_probe::report(&facts(result));
    }

    /// A child sees exactly the environment the sandbox was made with, and
    /// its own `TMPDIR`; the `n`th child starts in `<n>/cwd` and has
    /// `<n>/tmp` as its `TMPDIR`, under the sandbox's own directory, which
    /// goes with the sandbox.
    #[test]
    fn a_child_has_the_sandboxes_environment_directory_and_tmpdir() {
        let environment = vec![(OsString::from("ONLY"), OsString::from("this"))];
        let mut sandbox = Sandbox::new(base(), environment).expect("a sandbox");
        let root = sandbox.root().to_path_buf();
        let mut out = |program: &str, args: &[&str]| {
            let out = sandbox
                .run(Path::new(program), args, default_timeout())
                .expect("ran");
            assert!(out.status.success(), "{program}: {:?}", out.status);
            String::from_utf8(out.stdout).expect("UTF-8")
        };
        let first = out("/usr/bin/env", &[]);
        let second = out("/usr/bin/env", &[]);
        let pwd = out("/bin/pwd", &[]);
        let tmpdir = |env: &str| {
            let mut lines: Vec<&str> = env.lines().collect();
            lines.sort_unstable();
            assert_eq!(lines.len(), 2, "{env}");
            assert_eq!(lines[0], "ONLY=this");
            PathBuf::from(lines[1].strip_prefix("TMPDIR=").expect("TMPDIR"))
        };
        assert_eq!(tmpdir(&first), root.join("0/tmp"));
        assert_eq!(tmpdir(&second), root.join("1/tmp"));
        assert_eq!(pwd.trim_end(), root.join("2/cwd").to_str().unwrap());
        drop(sandbox);
        assert!(!root.exists());
    }

    /// What one child leaves behind, a later child of the same sandbox
    /// neither finds in its own directory nor may read in the other's, though
    /// the policy grant a tree above the sandbox's directory.
    #[test]
    fn what_a_child_leaves_no_later_child_reads() {
        let above = Sandbox::new(base(), Vec::new())
            .expect("a sandbox")
            .root()
            .parent()
            .expect("the sandbox's directory has a parent")
            .to_path_buf();
        let policies = [
            ("base", base()),
            ("above", base().tree(&above).expect("a tree")),
        ];
        for (label, policy) in policies {
            let mut sandbox = Sandbox::new(policy, Vec::new()).expect("a sandbox");
            let root = sandbox.root().to_path_buf();
            assert!(root.starts_with(&above), "{label}: {root:?}");
            let mut run_here = |program: &str, args: &[&str]| {
                sandbox
                    .run(Path::new(program), args, default_timeout())
                    .expect("ran")
            };
            let wrote = run_here(
                "/bin/sh",
                &["-c", r#"printf x > left && printf x > "$TMPDIR/left""#],
            );
            assert!(wrote.status.success(), "{label}: {wrote:?}");
            assert!(root.join("0/cwd/left").exists() && root.join("0/tmp/left").exists());
            let here = run_here("/bin/test", &["-e", "left"]);
            assert_eq!(here.status.code(), Some(1), "{label}: {here:?}");
            for left in ["0/cwd/left", "0/tmp/left"] {
                let there = run_here("/bin/test", &["-e", root.join(left).to_str().unwrap()]);
                assert!(killed(&there), "{label}, {left}: {there:?}");
            }
        }
    }

    #[test]
    fn the_sandbox_sets_tmpdir_itself() {
        let environment = vec![(OsString::from("TMPDIR"), OsString::from("/tmp"))];
        assert!(matches!(
            Sandbox::new(base(), environment),
            Err(SandboxError::Reserved(_))
        ));
    }

    /// Every firmlink this machine lists is withheld, whether or not it
    /// exists now: one that appears later is mutable data under a system
    /// tree a policy grants whole.
    #[test]
    fn every_firmlink_is_carved_out_whether_or_not_it_exists() {
        let policy = Policy::new()
            .tree("/")
            .and_then(Policy::carve_out_firmlinks)
            .expect("the firmlinks");
        let profile = policy.profile();
        let list = std::fs::read_to_string("/usr/share/firmlinks").expect("the firmlink list");
        let links: Vec<&str> = list
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.split('\t').next().unwrap_or(l))
            .collect();
        assert!(!links.is_empty());
        for link in links {
            assert!(!policy.permits(Path::new(link), Access::Read), "{link}");
            let rule = format!("(deny file-read* (with send-signal SIGKILL) (subpath \"{link}\"))");
            assert!(profile.contains(&rule), "{link}: {profile}");
        }
    }

    /// An entry the sandbox would not judge as written is refused when it is
    /// added.
    #[test]
    fn an_entry_the_sandbox_cannot_match_is_refused() {
        let (_dir, root) = canonical_tempdir();
        std::fs::create_dir(root.join("d")).unwrap();
        std::fs::write(root.join("d/f"), "").unwrap();
        std::fs::write(root.join("quo\"te"), "").unwrap();
        std::os::unix::fs::symlink(root.join("d"), root.join("link")).unwrap();
        let r = |s: &str| root.join(s);
        let text = |s: &str| format!("{}{s}", root.display());
        let cases: Vec<(&str, Result<Policy, PolicyError>)> = vec![
            ("relative", Policy::new().tree("d")),
            ("dot-dot", Policy::new().file(text("/d/../d/f"))),
            ("dot", Policy::new().file(text("/d/./f"))),
            ("double slash", Policy::new().file(text("/d//f"))),
            ("trailing slash", Policy::new().tree(text("/d/"))),
            ("quote", Policy::new().file(r("quo\"te"))),
            ("missing", Policy::new().stat(r("missing"))),
            ("tree through a link", Policy::new().tree(r("link"))),
            ("file under a link", Policy::new().file(r("link/f"))),
            ("program through a link", Policy::new().program(r("link"))),
            (
                "firmlinked tree",
                Policy::new().tree(format!("/System/Volumes/Data{}", text("/d"))),
            ),
            (
                "firmlinked carve-out",
                Policy::new().carve_out("/System/Volumes/Data/Users"),
            ),
            (
                "firmlinked file",
                Policy::new().file("/System/Volumes/Data/Users"),
            ),
        ];
        // On a case-insensitive volume a recased name is an alias.
        let recased: Vec<(&str, Result<Policy, PolicyError>)> = if r("D").exists() {
            vec![
                ("recased tree", Policy::new().tree(r("D"))),
                ("recased file", Policy::new().file(r("d/F"))),
                ("recased stat", Policy::new().stat(r("D/f"))),
                ("recased link node", Policy::new().file(r("LINK"))),
            ]
        } else {
            Vec::new()
        };
        let cases = cases.into_iter().chain(recased);
        for (label, result) in cases {
            assert!(result.is_err(), "{label}: accepted");
        }
        // A link node itself may be a file entry.
        Policy::new().file(r("link")).expect("a link node");
    }
}
