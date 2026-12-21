//! The sandbox a cached oracle runs in (`borzoi_oracle_harness::sandbox`),
//! held to its policy's model and to the facts about macOS's sandbox the model
//! rests on.
//!
//! Every confined process here is a system program (`/bin/cat`, `/bin/ls`,
//! `/bin/bash`, `/bin/echo`), each with one name (a hard-linked file cannot be
//! an entry), or a script of the test's own that `/bin/echo` interprets, so
//! what it touches is known: `cat` reads the file it is given, `ls` lists the
//! directory it is given without reading its entries, `ls -d` reads the
//! path's metadata and nothing else, and `echo` reads nothing.

#[cfg(not(target_os = "macos"))]
#[test]
fn the_sandbox_is_refused_off_macos() {
    use borzoi_oracle_harness::sandbox::{Policy, Sandbox, SandboxError};
    assert!(matches!(
        Sandbox::new(Policy::new()),
        Err(SandboxError::Unavailable)
    ));
}

#[cfg(target_os = "macos")]
mod macos {
    use std::os::unix::process::ExitStatusExt;
    use std::path::{Path, PathBuf};
    use std::process::Output;

    use borzoi_oracle_harness::default_timeout;
    use borzoi_oracle_harness::sandbox::{
        self, Access, Environment, Policy, PolicyError, Sandbox, SandboxError, Variable,
    };
    use proptest::prelude::*;

    /// What the confined system programs themselves need: the system's
    /// libraries and the programs, and the device files. The shell is
    /// `/bin/bash` itself: `/bin/sh` runs whichever shell a selector names. No
    /// firmlink is carved out, so a path no entry covers is withheld by the
    /// profile's default alone: the test trees are under `/private`, itself a
    /// firmlink.
    fn base() -> Policy {
        let mut policy = Policy::new()
            .tree("/System")
            .and_then(|p| p.tree("/usr"))
            .and_then(|p| p.tree("/dev"))
            .and_then(|p| p.file("/"))
            .and_then(|p| p.file("/bin"))
            .expect("the base policy's system paths");
        for program in [
            "/bin/bash",
            "/bin/cat",
            "/bin/echo",
            "/bin/ls",
            "/bin/pwd",
            "/usr/bin/env",
        ] {
            policy = policy.program(program).expect("a system program");
        }
        policy
    }

    /// Run `program args` in a fresh sandbox under `policy`.
    fn run(policy: Policy, program: &str, args: &[&str]) -> Output {
        Sandbox::new(policy)
            .expect("a sandbox")
            .run(
                Path::new(program),
                args,
                &Environment::new(),
                default_timeout(),
            )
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
    /// path relative to the root, directories first. Each file is a script
    /// `/bin/echo` interprets, which prints its own path when started.
    struct Tree {
        _dir: tempfile::TempDir,
        root: PathBuf,
        dirs: Vec<PathBuf>,
        files: Vec<PathBuf>,
    }

    /// A tree of directories and files, each file a script naming its own
    /// path ([`script`]), removed when dropped.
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
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(f, script(f)).expect("a file");
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755))
                .expect("an executable file");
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

    /// A tree file's contents: a script that `/bin/echo` interprets, so that
    /// starting it prints its path, and that holds its path, so that reading
    /// it tells it from the other files.
    fn script(path: &Path) -> String {
        format!("#!/bin/echo\n{}\n", path.display())
    }

    #[derive(Clone, Copy, Debug)]
    enum Entry {
        Tree,
        File,
        Stat,
        Program,
        CarveOut,
    }

    /// What a generated case does to its node.
    #[derive(Clone, Copy, Debug)]
    enum Probe {
        Read,
        Stat,
        /// Start a file as a program.
        Start,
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
        prop_oneof![
            Just(None),
            Just(Some(Entry::File)),
            Just(Some(Entry::Stat)),
            Just(Some(Entry::Program)),
        ]
    }

    fn any_probe() -> impl Strategy<Value = Probe> {
        prop_oneof![Just(Probe::Read), Just(Probe::Stat), Just(Probe::Start)]
    }

    fn with_entry(policy: Policy, path: &Path, entry: Option<Entry>) -> Policy {
        match entry {
            None => policy,
            Some(Entry::Tree) => policy.tree(path).expect("a tree"),
            Some(Entry::File) => policy.file(path).expect("a file"),
            Some(Entry::Stat) => policy.stat(path).expect("a stat"),
            Some(Entry::Program) => policy.program(path).expect("a program"),
            Some(Entry::CarveOut) => policy.carve_out(path).expect("a carve-out"),
        }
    }

    /// For a policy over the tree's nodes and any one access to a node, the
    /// real sandbox kills the program making it exactly when the model
    /// withholds it, and otherwise the access succeeds: a read, a listing or
    /// a stat ([`Policy::permits`]), or the start of a file as a program
    /// ([`Policy::may_start`]). One tree serves every case.
    #[test]
    fn the_sandbox_decides_as_the_model_does() {
        let t = tree();
        let cases = (
            proptest::collection::vec((any_entry(), any_entry()), 4),
            proptest::collection::vec((any_entry(), point_entry()), 4),
            any::<bool>(),
            0usize..4,
            any_probe(),
        );
        let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
            cases: 96,
            ..ProptestConfig::default()
        });
        let result = runner.run(
            &cases,
            |(dir_entries, file_entries, probe_file, index, probe)| {
                let mut policy = base();
                // Two entries a node, so a grant and a carve-out can meet at
                // one depth.
                for (d, (e1, e2)) in t.dirs.iter().zip(&dir_entries) {
                    policy = with_entry(with_entry(policy, d, *e1), d, *e2);
                }
                for (f, (e1, e2)) in t.files.iter().zip(&file_entries) {
                    policy = with_entry(with_entry(policy, f, *e1), f, *e2);
                }
                let path = if probe_file {
                    &t.files[index]
                } else {
                    &t.dirs[index]
                };
                // A directory is not started; its probe is a listing.
                let probe = match probe {
                    Probe::Start if !probe_file => Probe::Read,
                    probe => probe,
                };
                let expected = match probe {
                    Probe::Read => policy.permits(path, Access::Read),
                    Probe::Stat => policy.permits(path, Access::Stat),
                    Probe::Start => policy.may_start(path),
                };
                let path_text = path.to_str().expect("UTF-8");
                let out = match (probe, probe_file) {
                    (Probe::Read, true) => run(policy, "/bin/cat", &[path_text]),
                    (Probe::Read, false) => run(policy, "/bin/ls", &[path_text]),
                    (Probe::Stat, _) => run(policy, "/bin/ls", &["-d", path_text]),
                    (Probe::Start, _) => run(
                        policy,
                        "/bin/bash",
                        &["-c", r#"exec "$1""#, "bash", path_text],
                    ),
                };
                if expected {
                    prop_assert!(
                        out.status.success(),
                        "{probe:?} {path:?} permitted, yet {:?}",
                        out
                    );
                    match (probe, probe_file) {
                        (Probe::Read, true) => {
                            prop_assert_eq!(out.stdout, script(path).into_bytes());
                        }
                        (Probe::Start, _) => {
                            prop_assert_eq!(out.stdout, format!("{path_text}\n").into_bytes());
                        }
                        _ => {}
                    }
                } else {
                    prop_assert!(killed(&out), "{probe:?} {path:?} withheld, yet {:?}", out);
                }
                Ok(())
            },
        );
        if let Err(e) = result {
            panic!("{e}");
        }
    }

    /// A program's first start after it is written reads the metadata of the
    /// link at the root its path is also reached through, which its entry
    /// grants: each script here, under `/private/tmp` and so reached through
    /// `/tmp` too, starts the first time it is run, and again.
    #[test]
    fn a_program_starts_the_first_time_it_is_run() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .tempdir_in("/private/tmp")
            .expect("a directory under /private/tmp");
        let root = sandbox::judged(dir.path()).expect("a judged spelling");
        for n in 0..4 {
            let program = root.join(format!("p{n}"));
            std::fs::write(&program, script(&program)).expect("a script");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("an executable file");
            let text = program.to_str().expect("UTF-8");
            // The entry grants `/tmp`'s metadata, and no other root entry's
            // the base does not.
            let granted = base().program(&program).expect("a program");
            let extra: Vec<PathBuf> = std::fs::read_dir("/")
                .expect("the root's entries")
                .map(|e| e.expect("a root entry").path())
                .filter(|p| granted.permits(p, Access::Stat) && !base().permits(p, Access::Stat))
                .collect();
            assert_eq!(extra, [PathBuf::from("/tmp")]);
            for run_number in 0..2 {
                let policy = base().program(&program).expect("a program");
                let out = run(policy, "/bin/bash", &["-c", r#"exec "$1""#, "bash", text]);
                assert!(
                    out.status.success(),
                    "start {run_number} of {program:?}: {out:?}"
                );
                assert_eq!(out.stdout, format!("{text}\n").into_bytes());
            }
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
    /// path it is: a read through a link, whether the link is the last
    /// component or a directory on the way, lives exactly when both are
    /// granted.
    #[test]
    fn a_link_needs_its_node_and_its_target() {
        let (_dir, root) = canonical_tempdir();
        let node = root.join("node");
        let target = root.join("target");
        std::fs::create_dir_all(&node).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("f"), "target").unwrap();
        std::os::unix::fs::symlink(target.join("f"), node.join("leaf")).unwrap();
        std::os::unix::fs::symlink(&target, node.join("dir")).unwrap();
        let through = [node.join("leaf"), node.join("dir/f")];
        for path in &through {
            for (node_granted, target_granted) in [(true, true), (true, false), (false, true)] {
                let mut policy = base();
                if node_granted {
                    policy = policy.tree(&node).expect("a tree");
                }
                if target_granted {
                    policy = policy.tree(&target).expect("a tree");
                }
                let out = run(policy, "/bin/cat", &[path.to_str().unwrap()]);
                let case = format!("{path:?}, node {node_granted}, target {target_granted}");
                if node_granted && target_granted {
                    assert!(out.status.success(), "{case}: {out:?}");
                    assert_eq!(out.stdout, b"target", "{case}");
                } else {
                    assert!(killed(&out), "{case}: {out:?}");
                }
            }
        }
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
                script(&file).as_bytes(),
                "{alias}"
            );
            assert!(killed(&run(base(), "/bin/cat", &[alias])), "{alias}");
        }
        // Under the firmlinks' carve-outs, `/usr/local` is withheld however
        // it is spelt, and granted back however it is spelt: what kills is
        // the access to it, not anything `ls` needs.
        let carved = || base().carve_out_firmlinks().expect("the firmlinks");
        let regranted = || carved().stat("/usr/local").expect("a stat");
        for spelling in ["/System/Volumes/Data/usr/local", "/usr/local"] {
            assert!(
                killed(&run(carved(), "/bin/ls", &["-d", spelling])),
                "{spelling}"
            );
            let out = run(regranted(), "/bin/ls", &["-d", spelling]);
            assert!(out.status.success(), "{spelling}: {out:?}");
        }
    }

    /// A path no entry covers is withheld: reading it or its metadata kills,
    /// with no carve-out above it.
    #[test]
    fn a_path_no_entry_covers_is_withheld() {
        let t = tree();
        let file = t.root.join("i");
        let text = file.to_str().unwrap();
        assert!(!base().permits(&file, Access::Stat));
        assert!(killed(&run(base(), "/bin/cat", &[text])));
        assert!(killed(&run(base(), "/bin/ls", &["-d", text])));
        assert!(killed(&run(base(), "/bin/ls", &[t.root.to_str().unwrap()])));
    }

    /// A path that does not exist is not judged: probing it answers that it
    /// does not exist, and once it exists the same probe kills.
    #[test]
    fn an_absent_path_is_unjudged_until_it_exists() {
        let (_dir, root) = canonical_tempdir();
        let path = root.join("later");
        let text = path.to_str().unwrap();
        let policy = base;
        let out = run(policy(), "/bin/ls", &["-d", text]);
        assert_eq!(out.status.code(), Some(1), "absent, unjudged: {out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("No such file or directory"),
            "absent, not ENOENT: {out:?}"
        );
        std::fs::write(&path, "now").unwrap();
        assert!(killed(&run(policy(), "/bin/ls", &["-d", text])));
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
            .args(["/bin/bash", "-c", script])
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
        let out = run(base(), "/bin/bash", &["-c", &script]);
        assert!(out.status.success(), "{:?}", out.status);
        // 137: the shell's report of a child killed by signal 9.
        assert_eq!(out.stdout, b"went-on-after-137\n");
    }

    /// Starting a program the policy does not name kills the process that
    /// tries, though the policy lets it read the program; the sandbox refuses
    /// to start one itself, unstarted. The same start under a policy that
    /// adds only the program's entry succeeds, so the kill is the `exec`'s.
    #[test]
    fn a_program_outside_the_policy_is_not_started() {
        let readable = || base().file("/bin/sleep").expect("a file");
        let read = run(readable(), "/bin/cat", &["/bin/sleep"]);
        assert!(read.status.success() && !read.stdout.is_empty(), "{read:?}");
        let start = ["-c", "exec /bin/sleep 0"];
        let out = run(readable(), "/bin/bash", &start);
        assert!(killed(&out), "{:?}", out.status);
        let started = run(
            base().program("/bin/sleep").expect("a program"),
            "/bin/bash",
            &start,
        );
        assert!(started.status.success(), "{started:?}");
        let mut sandbox = Sandbox::new(readable()).expect("a sandbox");
        assert!(matches!(
            sandbox.run(
                Path::new("/bin/sleep"),
                &["0"],
                &Environment::new(),
                default_timeout()
            ),
            Err(SandboxError::NotAProgram(_))
        ));
    }

    /// The variable naming the directory whose files
    /// [`stdio_child`] puts on its own standard streams.
    const STDIO_DIR: &str = "BORZOI_SANDBOX_STDIO_DIR";

    /// A sandboxed child inherits none of its parent's standard streams: they
    /// are often files the policy does not cover (a test run's output sent to
    /// a log), and the sandbox kills a child that so much as inspects one.
    /// Run in a child copy of this binary whose stdin, stdout and stderr are
    /// files outside the policy.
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
        std::fs::write(dir.join("in"), "the parent's stdin\n").expect("the stdin file");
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
            // The child's stdin is empty: its first read finds its end.
            let script = r#"if IFS= read -r stdin; then printf 'stdin:%s\n' "$stdin"; else printf 'stdin-empty\n'; fi; { IFS= read -r _; IFS= read -r line; } < "$1"; printf 'out:%s\n' "$line"; printf 'err:%s\n' "$line" >&2"#;
            let out = Sandbox::new(policy)
                .expect("a sandbox")
                .run(
                    Path::new("/bin/bash"),
                    &["-c", script, "sh", granted.to_str().unwrap()],
                    &Environment::new(),
                    default_timeout(),
                )
                .expect("ran");
            assert!(out.status.success(), "sh: {out:?}");
            assert_eq!(
                out.stdout,
                format!("stdin-empty\nout:{}\n", granted.display()).as_bytes()
            );
            assert_eq!(
                out.stderr,
                format!("err:{}\n", granted.display()).as_bytes()
            );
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

    /// A child's environment is its own `TMPDIR` and nothing else; the `n`th
    /// child starts in `<n>/cwd` and has `<n>/tmp` as its `TMPDIR`, under
    /// the sandbox's own directory, which goes with the sandbox.
    #[test]
    fn a_child_has_its_own_directory_and_tmpdir_and_no_other_environment() {
        let mut sandbox = Sandbox::new(base()).expect("a sandbox");
        let root = sandbox.root().to_path_buf();
        let mut out = |program: &str, args: &[&str]| {
            let out = sandbox
                .run(
                    Path::new(program),
                    args,
                    &Environment::new(),
                    default_timeout(),
                )
                .expect("ran");
            assert!(out.status.success(), "{program}: {:?}", out.status);
            String::from_utf8(out.stdout).expect("UTF-8")
        };
        let first = out("/usr/bin/env", &[]);
        let second = out("/usr/bin/env", &[]);
        let pwd = out("/bin/pwd", &[]);
        let tmpdir = |env: &str| {
            let lines: Vec<&str> = env.lines().collect();
            assert_eq!(lines.len(), 1, "{env}");
            PathBuf::from(lines[0].strip_prefix("TMPDIR=").expect("TMPDIR"))
        };
        assert_eq!(tmpdir(&first), root.join("0/tmp"));
        assert_eq!(tmpdir(&second), root.join("1/tmp"));
        assert_eq!(pwd.trim_end(), root.join("2/cwd").to_str().unwrap());
        drop(sandbox);
        assert!(!root.exists());
    }

    /// A value of `variable` as its oracle is given one.
    fn plain(variable: Variable) -> &'static str {
        match variable {
            Variable::FcsLangVersion => "preview",
            Variable::FcsDefines => "DEBUG;TRACE",
            Variable::FcsExtraRefs => "/nonexistent/A.dll",
            Variable::FcsExclusiveRefs => "1",
            Variable::FcsDumpPlant => "referenced-cache",
        }
    }

    /// The name `fcs-dump` reads `variable` by, spelt here apart from
    /// [`Variable::name`], so a misspelt or shared name there fails the
    /// delivery test.
    fn read_as(variable: Variable) -> &'static str {
        match variable {
            Variable::FcsLangVersion => "BORZOI_FCS_LANGVERSION",
            Variable::FcsDefines => "BORZOI_FCS_DEFINES",
            Variable::FcsExtraRefs => "BORZOI_FCS_EXTRA_REFS",
            Variable::FcsExclusiveRefs => "BORZOI_FCS_EXCLUSIVE_REFS",
            Variable::FcsDumpPlant => "BORZOI_FCS_DUMP_PLANT",
        }
    }

    /// The environment `/usr/bin/env` sees in a child of `sandbox` under
    /// `environment`, by name.
    fn child_environment(
        sandbox: &mut Sandbox,
        environment: &Environment,
    ) -> std::collections::BTreeMap<String, String> {
        let out = sandbox
            .run(
                Path::new("/usr/bin/env"),
                &["-0"],
                environment,
                default_timeout(),
            )
            .expect("ran");
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8(out.stdout).expect("UTF-8");
        text.split_terminator('\0')
            .map(|line| {
                let (name, value) = line.split_once('=').expect("NAME=value");
                (name.to_owned(), value.to_owned())
            })
            .collect()
    }

    /// The name and value of each variable of `set`, and `TMPDIR` the `n`th
    /// child's, as `/usr/bin/env` reports them.
    fn expected(
        sandbox: &Sandbox,
        n: usize,
        set: &[(Variable, String)],
    ) -> std::collections::BTreeMap<String, String> {
        let tmp = sandbox.root().join(format!("{n}/tmp"));
        set.iter()
            .map(|(v, value)| (read_as(*v).to_owned(), value.clone()))
            .chain([("TMPDIR".to_owned(), tmp.to_str().unwrap().to_owned())])
            .collect()
    }

    /// A child sees exactly the variables it is given, each with its value,
    /// and its own `TMPDIR`: for every set of [`Variable`]s, some of them
    /// with hostile values (`hostile::value`) mixed in, and for each hostile
    /// value given to every variable at once. A value a later write replaces
    /// is seen as the later one.
    #[test]
    fn a_child_sees_exactly_the_variables_it_is_given() {
        use borzoi_oracle_harness::hostile::{self, coverage, value};
        use std::collections::BTreeSet;
        const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-oracle-harness \
             --test sandbox macos::a_child_sees_exactly_the_variables_it_is_given";
        let census = coverage::open(file!(), "sandbox_environment", &[]);
        let mut sandbox = Sandbox::new(base()).expect("a sandbox");
        let mut n = 0;
        let mut check =
            |sandbox: &mut Sandbox, environment: Environment, set: Vec<(Variable, String)>| {
                let seen = child_environment(sandbox, &environment);
                assert_eq!(seen, expected(sandbox, n, &set), "{environment:?}");
                n += 1;
            };
        // `variable` given `entry`'s value in `environment`, and the value the
        // child should see: a value a later write replaces is seen as the
        // later one.
        let give = |environment: Environment, variable: Variable, entry: &value::Value| {
            let hostile = entry.render(plain(variable));
            let environment = environment
                .set(variable, hostile.as_str())
                .expect("a value");
            match entry.write {
                value::Write::Final => (environment, hostile),
                value::Write::ThenPlain => (
                    environment.set(variable, plain(variable)).expect("a value"),
                    plain(variable).to_owned(),
                ),
            }
        };
        // Every set of variables, plain; one case in `hostile::RATE` gives
        // each variable it sets a hostile value instead.
        let alphabet = value::alphabet();
        for subset in 0u64..1 << Variable::ALL.len() {
            let entropy = subset.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(17);
            let mixes = hostile::mixes(entropy);
            let mut environment = Environment::new();
            let mut set = Vec::new();
            let mut reached = BTreeSet::new();
            for (i, v) in Variable::ALL.into_iter().enumerate() {
                if subset & (1 << i) == 0 {
                    continue;
                }
                if mixes {
                    let entry = alphabet.pick(entropy.rotate_left(8 * i as u32 + 8));
                    let (given, seen) = give(environment, v, &entry.value);
                    environment = given;
                    set.push((v, seen));
                    reached.insert(entry.dimension);
                } else {
                    environment = environment.set(v, plain(v)).expect("a value");
                    set.push((v, plain(v).to_owned()));
                }
            }
            check(&mut sandbox, environment, set);
            census.reached(&reached, "delivered");
        }
        // Each hostile value, given to every variable at once.
        for entry in alphabet.entries() {
            let mut environment = Environment::new();
            let mut set = Vec::new();
            for v in Variable::ALL {
                let (given, seen) = give(environment, v, &entry.value);
                environment = given;
                set.push((v, seen));
            }
            check(&mut sandbox, environment, set);
            census.reached(&BTreeSet::from([entry.dimension]), "delivered");
        }
        census.finish(REGENERATE);
    }

    /// No environment holds a NUL, so a value holding one is refused, naming
    /// its variable.
    #[test]
    fn a_value_holding_a_nul_is_refused() {
        for v in Variable::ALL {
            let refused = Environment::new().set(v, "a\0b").expect_err("a NUL");
            assert_eq!(refused.variable, v);
        }
    }

    /// What one child leaves behind, a later child of the same sandbox
    /// neither finds in its own directory nor may read in the other's, though
    /// the policy grant a tree above the sandbox's directory.
    #[test]
    fn what_a_child_leaves_no_later_child_reads() {
        let above = Sandbox::new(base())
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
            let mut sandbox = Sandbox::new(policy).expect("a sandbox");
            let root = sandbox.root().to_path_buf();
            assert!(root.starts_with(&above), "{label}: {root:?}");
            let mut run_here = |program: &str, args: &[&str]| {
                sandbox
                    .run(
                        Path::new(program),
                        args,
                        &Environment::new(),
                        default_timeout(),
                    )
                    .expect("ran")
            };
            let wrote = run_here(
                "/bin/bash",
                &["-c", r#"printf x > left && printf x > "$TMPDIR/left""#],
            );
            assert!(wrote.status.success(), "{label}: {wrote:?}");
            assert!(root.join("0/cwd/left").exists() && root.join("0/tmp/left").exists());
            let here = run_here("/bin/ls", &["-d", "left"]);
            assert_eq!(here.status.code(), Some(1), "{label}: {here:?}");
            for left in ["0/cwd/left", "0/tmp/left"] {
                let there = run_here("/bin/ls", &["-d", root.join(left).to_str().unwrap()]);
                assert!(killed(&there), "{label}, {left}: {there:?}");
            }
        }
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
        std::fs::write(root.join("one"), "").unwrap();
        std::fs::hard_link(root.join("one"), root.join("two")).unwrap();
        std::os::unix::fs::symlink(root.join("one"), root.join("to-one")).unwrap();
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
            ("hard-linked file", Policy::new().file(r("one"))),
            ("hard-linked stat", Policy::new().stat(r("two"))),
            ("hard-linked program", Policy::new().program(r("one"))),
            ("hard-linked tree", Policy::new().tree(r("two"))),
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
        // A link node itself may be a file entry, though its target has two
        // names.
        Policy::new().file(r("link")).expect("a link node");
        Policy::new().file(r("to-one")).expect("a link node");
        assert!(sandbox::judged(&r("one")).is_err());
        assert!(sandbox::judged(&r("to-one")).is_err());
    }
}
