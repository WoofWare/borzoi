//! The command that generates a project's files (`borzoi_generate::execute`), on a disk: a
//! project of [`generate`](super::generate)'s in a temporary directory, whose generated files
//! are there or not, right or wrong, before it is run.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::PathBuf;
use std::time::SystemTime;

use borzoi_generate::{Arguments, BadArguments, Done, Error, Outdated, Run, execute};
use proptest::prelude::*;
use tempfile::TempDir;

use super::generate::{FILES, FIXTURE, SOURCES, output, project};

/// A project on disk, in `project` of a directory of its own.
struct OnDisk {
    root: TempDir,
}

impl OnDisk {
    fn new(manifest: &str) -> OnDisk {
        let root = tempfile::tempdir().unwrap();
        let on_disk = OnDisk { root };
        fs::create_dir(on_disk.path("")).unwrap();
        on_disk.put("P.fsproj.borzoi.toml", manifest.as_bytes());
        on_disk.put("g.wasm", &FIXTURE);
        for (path, text) in SOURCES {
            on_disk.put(path, text.as_bytes());
        }
        on_disk
    }

    fn path(&self, path: &str) -> PathBuf {
        self.root.path().join("project").join(path)
    }

    fn put(&self, path: &str, contents: &[u8]) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn run(&self, check: bool) -> Done {
        let manifest = self.path("P.fsproj.borzoi.toml");
        execute(&Run { check, manifest })
    }

    /// The errors of a run that has some, each without the manifest that starts it. Nothing on
    /// disk is changed by it, nor made and removed again.
    fn refused(&self, check: bool) -> Vec<String> {
        let before = self.everything();
        let done = self.run(check);
        assert_eq!(done.said, "", "{}", done.errors);
        assert!(self.everything() == before, "changed: {}", done.errors);
        let start = format!("{}: error: ", self.path("P.fsproj.borzoi.toml").display());
        let errors = done
            .errors
            .lines()
            .map(|line| line.strip_prefix(&start).expect(line));
        let errors: Vec<String> = errors.map(str::to_owned).collect();
        assert!(!errors.is_empty());
        errors
    }

    /// Everything in the directory, following no link.
    fn everything(&self) -> BTreeMap<PathBuf, Entry> {
        let mut all = BTreeMap::new();
        let mut left = vec![self.root.path().to_owned()];
        while let Some(directory) = left.pop() {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                let metadata = fs::symlink_metadata(&path).unwrap();
                let modified = metadata.modified().unwrap();
                let entry = if metadata.is_dir() {
                    left.push(path.clone());
                    Entry::Directory(modified)
                } else if metadata.is_file() {
                    Entry::File(fs::read(&path).unwrap(), metadata.ino(), modified)
                } else {
                    Entry::Link(fs::read_link(&path).unwrap())
                };
                all.insert(path, entry);
            }
        }
        all
    }

    /// Each file in the directory: its contents, which file it is and when it was written.
    fn files(&self) -> BTreeMap<PathBuf, (Vec<u8>, u64, SystemTime)> {
        let all = self.everything().into_iter();
        all.filter_map(|(path, entry)| match entry {
            Entry::File(contents, inode, modified) => Some((path, (contents, inode, modified))),
            Entry::Directory(_) | Entry::Link(_) => None,
        })
        .collect()
    }
}

/// What something on disk is.
#[derive(PartialEq, Eq)]
enum Entry {
    /// What it holds, which file it is and when it was written.
    File(Vec<u8>, u64, SystemTime),
    /// When something in it was last made, renamed or removed.
    Directory(SystemTime),
    /// Where it leads.
    Link(PathBuf),
}

/// What an output is before the command is run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Before {
    Missing,
    Wrong,
    Right,
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// The command's life. A check says which outputs are not as they are to be, and writes
    /// nothing; generating writes those and touches no other file; and then a check passes
    /// and generating again does nothing.
    #[test]
    fn what_is_written_is_what_differed(
        project in project(),
        before in prop::array::uniform4(prop::sample::select(vec![
            Before::Missing,
            Before::Wrong,
            Before::Right,
        ])),
    ) {
        let on_disk = OnDisk::new(&project.manifest(0));
        let count = project.made_from.len();
        let mut wanted = BTreeMap::new();
        let mut differ = Vec::new();
        for i in 0..count {
            let (file, text) = (format!("Gen/{}", FILES[i]), project.expected(i));
            match before[i] {
                Before::Missing => differ.push(format!("{file} is not generated yet")),
                Before::Wrong => {
                    on_disk.put(&file, format!("{text}\n").as_bytes());
                    differ.push(format!("{file} is out of date"));
                }
                Before::Right => on_disk.put(&file, text.as_bytes()),
            }
            wanted.insert(on_disk.path(&file), text);
        }
        differ.sort();
        if !differ.is_empty() {
            let mut errors = on_disk.refused(true);
            errors.sort();
            prop_assert_eq!(&errors, &differ);
        }

        let earlier = on_disk.files();
        let done = on_disk.run(false);
        prop_assert_eq!(&done.errors, "");
        let written = differ.iter().map(|line| format!("wrote {}", line.split(' ').next().unwrap()));
        let mut said: Vec<String> = done.said.lines().map(str::to_owned).collect();
        said.sort();
        prop_assert_eq!(said, written.collect::<Vec<_>>());
        let later = on_disk.files();
        prop_assert_eq!(later.len(), earlier.len() + before[..count].iter().filter(|b| **b == Before::Missing).count());
        for (path, now) in &later {
            match wanted.get(path) {
                Some(text) => prop_assert_eq!(&now.0, text.as_bytes()),
                None => prop_assert!(earlier.get(path) == Some(now), "{path:?} is touched"),
            }
        }
        for (i, before) in before.iter().enumerate().take(count) {
            let path = on_disk.path(&format!("Gen/{}", FILES[i]));
            if *before == Before::Right {
                prop_assert!(earlier[&path] == later[&path], "{path:?} is touched");
            }
        }

        for check in [true, false] {
            prop_assert_eq!(on_disk.run(check), Done::default());
        }
        prop_assert!(on_disk.files() == later, "written again");
    }
}

fn one_output() -> String {
    format!(
        "version = 1\ndirectory = \"Gen\"\n{}",
        output("A.fs", &[("a", "one.fs")])
    )
}

/// What is in the directory and is no output is an error, and stays, and nothing is written
/// beside it. A check says what else is wrong as well. What has a name that starts with `.` is
/// not looked at, whatever the rest of the name is.
#[test]
fn what_is_no_output_is_an_error() {
    let on_disk = OnDisk::new(&one_output());
    on_disk.put("Gen/.gitattributes", b"* eol=lf\n");
    on_disk.put("Gen/.hidden/B.fs", b"");
    let not_utf8 = on_disk.path("Gen").join(OsStr::from_bytes(b".\xff"));
    // Not every system makes a file of such a name.
    let _ = fs::write(not_utf8, "");
    assert_eq!(on_disk.run(false).said, "wrote Gen/A.fs\n");
    // An output that was renamed: its old file is there, and the new is not.
    fs::rename(on_disk.path("Gen/A.fs"), on_disk.path("Gen/Old.fs")).unwrap();
    on_disk.put("Gen/sub/a.txt", b"");
    symlink(on_disk.path("one.fs"), on_disk.path("Gen/Link.fs")).unwrap();
    // The directory is told, and not what is in it.
    let paths = ["Gen/Link.fs", "Gen/Old.fs", "Gen/sub"];
    let is_told = |errors: &[String]| {
        for (error, path) in errors.iter().zip(paths) {
            let start = format!("{} is in the directory", on_disk.path(path).display());
            assert!(error.starts_with(&start), "{errors:?}");
        }
    };
    let errors = on_disk.refused(false);
    assert_eq!(errors.len(), 3, "{errors:?}");
    is_told(&errors);
    let errors = on_disk.refused(true);
    assert_eq!(errors.len(), 4, "{errors:?}");
    is_told(&errors);
    assert_eq!(errors[3], "Gen/A.fs is not generated yet");
}

/// A directory that no output is in is not looked into, so one that cannot be read hides
/// nothing.
#[test]
fn a_stray_directory_hides_nothing() {
    let on_disk = OnDisk::new(&one_output());
    let stray = on_disk.path("Gen/stray");
    fs::create_dir_all(&stray).unwrap();
    let allow = |mode| fs::set_permissions(&stray, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    let done = on_disk.run(true);
    allow(0o755);
    let errors: Vec<&str> = done.errors.lines().collect();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors[0].contains("Gen/stray is in the directory"),
        "{errors:?}"
    );
    assert!(
        errors[1].ends_with("Gen/A.fs is not generated yet"),
        "{errors:?}"
    );
}

/// One thing that cannot be read hides nothing else that is wrong: not an output, nor a
/// directory that one is in, nor an input.
#[test]
fn everything_that_is_wrong_is_told() {
    let files = ["A.fs", "B.fs", "C.fs", "sub/D.fs"];
    let outputs = files.map(|file| output(file, &[("a", "one.fs")])).concat();
    let on_disk = OnDisk::new(&format!("version = 1\ndirectory = \"Gen\"\n{outputs}"));
    assert_eq!(on_disk.run(false).errors, "");
    fs::remove_file(on_disk.path("Gen/B.fs")).unwrap();
    on_disk.put("Gen/C.fs", b"x");
    on_disk.put("Gen/Stray.fs", b"");
    let allow = |path: &str, mode| {
        fs::set_permissions(on_disk.path(path), fs::Permissions::from_mode(mode)).unwrap();
    };
    allow("Gen/A.fs", 0o000);
    if fs::read(on_disk.path("Gen/A.fs")).is_ok() {
        // Who runs the tests may read anything, as in some containers.
        return;
    }
    allow("Gen/sub", 0o000);
    let check = on_disk.run(true);
    let write = on_disk.run(false);
    fs::remove_file(on_disk.path("one.fs")).unwrap();
    let no_input = on_disk.run(true);
    allow("Gen/A.fs", 0o644);
    allow("Gen/sub", 0o755);

    let cannot_read = |path: &str| format!("cannot read {}", on_disk.path(path).display());
    let stray = format!(
        "{} is in the directory",
        on_disk.path("Gen/Stray.fs").display()
    );
    let in_the_way = [cannot_read("Gen/A.fs"), stray, cannot_read("Gen/sub")];
    let differ = ["Gen/B.fs is not generated yet", "Gen/C.fs is out of date"].map(String::from);
    let checked = [&in_the_way[..], &differ[..]].concat();
    let without_input = [&[cannot_read("one.fs")][..], &in_the_way[..]].concat();
    for (done, wanted) in [
        (check, checked),
        (write, in_the_way.to_vec()),
        (no_input, without_input),
    ] {
        assert_eq!(done.said, "");
        assert_eq!(done.errors.lines().count(), wanted.len(), "{}", done.errors);
        for (line, wanted) in done.errors.lines().zip(wanted) {
            assert!(
                line.contains(&format!(": error: {wanted}")),
                "{}",
                done.errors
            );
        }
    }
    assert_eq!(fs::read(on_disk.path("Gen/C.fs")).unwrap(), b"x");
}

/// A name is said on one line, whatever is in it.
#[test]
fn a_name_starts_no_line() {
    let on_disk = OnDisk::new(&one_output());
    assert_eq!(on_disk.run(false).errors, "");
    on_disk.put("Gen/x\n\u{1b}[31my", b"");
    let errors = on_disk.refused(true);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].contains(r"Gen/x\n\u{1b}[31my is in the"),
        "{errors:?}"
    );
}

/// A manifest that is a link to an output is refused, and not written over.
#[test]
fn a_manifest_that_is_an_output_is_refused() {
    let on_disk = OnDisk::new("");
    on_disk.put("Gen/A.fs", one_output().as_bytes());
    let manifest = on_disk.path("P.fsproj.borzoi.toml");
    fs::remove_file(&manifest).unwrap();
    symlink(on_disk.path("Gen/A.fs"), &manifest).unwrap();
    let errors = on_disk.refused(false);
    assert!(
        errors[0].ends_with("in the directory of the generated files"),
        "{errors:?}"
    );
}

/// A link is not written through: not one in an output's place, nor one in its directory's.
#[test]
fn a_link_leads_no_output_away() {
    let on_disk = OnDisk::new(&one_output());
    on_disk.put("../elsewhere/A.fs", b"");
    fs::create_dir(on_disk.path("Gen")).unwrap();
    symlink(on_disk.path("../elsewhere/A.fs"), on_disk.path("Gen/A.fs")).unwrap();
    let errors = on_disk.refused(false);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].contains("Gen/A.fs is to be a generated file"),
        "{errors:?}"
    );

    fs::remove_dir_all(on_disk.path("Gen")).unwrap();
    symlink(on_disk.path("../elsewhere"), on_disk.path("Gen")).unwrap();
    let errors = on_disk.refused(false);
    assert!(
        errors[0].contains("Gen is on the way to a generated file"),
        "{errors:?}"
    );
}

/// The directory itself, by another spelling that the system takes for it, is an error: the
/// project would not have the file on a system that does not.
#[test]
fn the_directory_is_there_by_its_own_spelling() {
    for directory in ["Gen", "a/Gen"] {
        let outputs = output("A.fs", &[]);
        let on_disk = OnDisk::new(&format!(
            "version = 1\ndirectory = {directory:?}\n{outputs}"
        ));
        fs::create_dir_all(on_disk.path(&directory.to_ascii_uppercase())).unwrap();
        if on_disk.path(directory).exists() {
            for check in [true, false] {
                let errors = on_disk.refused(check);
                assert_eq!(errors.len(), 1, "{errors:?}");
                assert!(
                    errors[0].contains("is spelt otherwise on disk"),
                    "{errors:?}"
                );
            }
        } else {
            assert_eq!(on_disk.run(false).errors, "");
        }
    }
}

/// How a directory is spelt cannot be known where its parent cannot be listed, so nothing is
/// written there that a check would then refuse.
#[test]
fn a_directory_whose_parent_cannot_be_listed_is_refused() {
    for directory in ["stage/Gen", "stage/deep/Gen"] {
        let outputs = output("A.fs", &[]);
        let on_disk = OnDisk::new(&format!(
            "version = 1\ndirectory = {directory:?}\n{outputs}"
        ));
        let stage = on_disk.path("stage");
        fs::create_dir(&stage).unwrap();
        let allow = |mode| fs::set_permissions(&stage, fs::Permissions::from_mode(mode)).unwrap();
        allow(0o311);
        // Who runs the tests may list anything, as in some containers.
        let is_listed = fs::read_dir(&stage).is_ok();
        let done = on_disk.run(false);
        allow(0o755);
        if !is_listed {
            let cannot = format!("cannot read {}", stage.display());
            assert!(done.errors.contains(&cannot), "{done:?}");
            assert_eq!(done.said, "");
            assert_eq!(fs::read_dir(&stage).unwrap().count(), 0);
        }
    }
}

/// A directory that no output is in is an error before anything is written, though nothing is
/// in it: one of an output's own name, and one that is on the way to an output but for the
/// case of a letter, which macOS would write to.
#[test]
fn a_directory_that_no_output_is_in_is_an_error() {
    let outputs = [output("A.fs", &[]), output("sub/B.fs", &[])].concat();
    let manifest = format!("version = 1\ndirectory = \"Gen\"\n{outputs}");
    for (directory, says) in [
        ("Gen/A.fs", "is to be a generated file"),
        ("Gen/Sub", "is in the directory"),
        ("Gen/sub/deep", "is in the directory"),
    ] {
        let on_disk = OnDisk::new(&manifest);
        fs::create_dir_all(on_disk.path(directory)).unwrap();
        for check in [true, false] {
            let errors = on_disk.refused(check);
            assert!(
                errors[0].contains(&format!("{directory} {says}")),
                "{errors:?}"
            );
        }
    }
}

/// What is written before something cannot be is said, and running again writes the rest.
#[test]
fn what_is_written_before_an_error_is_said() {
    let outputs = ["A.fs", "sub/B.fs", "z.fs"]
        .map(|file| output(file, &[]))
        .concat();
    let on_disk = OnDisk::new(&format!("version = 1\ndirectory = \"Gen\"\n{outputs}"));
    let sub = on_disk.path("Gen/sub");
    fs::create_dir_all(&sub).unwrap();
    let allow = |mode| fs::set_permissions(&sub, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o555);
    if fs::write(sub.join(".probe"), "").is_ok() {
        // Who runs the tests may write anywhere, as in some containers.
        return;
    }
    let done = on_disk.run(false);
    allow(0o755);
    assert_eq!(done.said, "wrote Gen/A.fs\n");
    assert!(
        done.errors.contains("cannot write ") && done.errors.contains("Gen/sub/B.fs"),
        "{done:?}"
    );
    assert_eq!(
        on_disk.run(false).said,
        "wrote Gen/sub/B.fs\nwrote Gen/z.fs\n"
    );
}

/// The plan writes where it looked: its paths do not depend on where the program is.
#[test]
fn a_plan_is_of_whole_paths() {
    let on_disk = OnDisk::new(&one_output());
    // As far as the root, and back down.
    let here = std::env::current_dir().unwrap();
    let up = "../".repeat(here.components().count());
    let manifest = on_disk.path("P.fsproj.borzoi.toml");
    let relative = PathBuf::from(format!(
        "{up}{}",
        manifest.display().to_string().trim_start_matches('/')
    ));
    assert!(relative.is_relative());
    let outdated = Outdated::of(&relative).unwrap();
    // A place that is not absolute would be told as it was given.
    fs::remove_dir_all(on_disk.path("")).unwrap();
    fs::write(on_disk.path("").to_str().unwrap().trim_end_matches('/'), "").unwrap();
    let Some(Error::Write(path, _)) = outdated.write().error else {
        panic!("a file is in the way");
    };
    assert!(path.is_absolute(), "{path:?}");
}

/// A refusal, of any output, leaves every file as it was, and says all that is wrong.
#[test]
fn a_refusal_writes_nothing() {
    let outputs = [
        output("A.fs", &[("a", "one.fs")]),
        output("B.fs", &[("a", "bad.fs")]),
        output("C.fs", &[("a", "x.json")]),
    ];
    let manifest = format!("version = 1\ndirectory = \"Gen\"\n{}", outputs.concat());
    let on_disk = OnDisk::new(&manifest);
    on_disk.put("bad.fs", b"let = 1\n");
    let errors = on_disk.refused(false);
    assert_eq!(errors.len(), 1, "a file is missing: {errors:?}");
    assert!(
        errors[0].starts_with("cannot read ") && errors[0].contains("x.json"),
        "{errors:?}"
    );
    on_disk.put("x.json", b"{}");
    let errors = on_disk.refused(false);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].starts_with("B.fs is not generated"), "{errors:?}");
    assert!(errors[1].starts_with("C.fs is not generated"), "{errors:?}");
    on_disk.put("P.fsproj.borzoi.toml", b"version = 2");
    assert!(on_disk.refused(false)[0].contains("version 2"));
    on_disk.put("P.fsproj.borzoi.toml", b"\xff");
    assert!(on_disk.refused(false)[0].contains("not UTF-8"));
}

/// An input that leads into the directory by another way than its path says is refused: what
/// is there may be old. So is a generator that does.
#[test]
fn an_input_that_leads_into_the_directory_is_refused() {
    // The last two are the directory itself where the system takes them for its name.
    for input in [
        "../project/Gen/A.fs",
        "link.fs",
        "links/A.fs",
        "gen/A.fs",
        "GEN/A.fs",
    ] {
        let of_an_input = [output("A.fs", &[]), output("B.fs", &[("a", input)])].concat();
        let of_a_generator = format!("[[output]]\nfile = \"A.fs\"\ngenerator = {input:?}\n");
        for outputs in [of_an_input, of_a_generator] {
            let on_disk = OnDisk::new(&format!("version = 1\ndirectory = \"Gen\"\n{outputs}"));
            on_disk.put("Gen/A.fs", b"module Old\n");
            symlink(on_disk.path("Gen/A.fs"), on_disk.path("link.fs")).unwrap();
            symlink(on_disk.path("Gen"), on_disk.path("links")).unwrap();
            let errors = on_disk.refused(false);
            let start = if on_disk.path(input).exists() {
                format!("{input} is ")
            } else {
                "cannot read ".to_owned()
            };
            assert!(errors[0].starts_with(&start), "{errors:?}");
        }
    }
}

/// An input in a directory that this system takes for that of the outputs, by a character
/// that is not ASCII, is refused: over every character of the basic plane, and directories
/// named by a letter or by a few that one character may be written for.
///
/// The system is asked, so this says little on Linux, where each name is its own.
#[test]
fn a_directory_by_another_spelling_is_the_directory() {
    let probe = tempfile::tempdir().unwrap();
    let letters = ('a'..='z').map(String::from);
    let several = [
        "ff", "fi", "fl", "ffi", "ffl", "st", "ss", "ij", "dz", "lj", "nj",
    ];
    for name in letters.chain(several.map(str::to_owned)) {
        fs::create_dir(probe.path().join(&name)).unwrap();
        fs::write(probe.path().join(&name).join("name"), name).unwrap();
    }
    let mut found = 0;
    for c in ('\u{80}'..='\u{ffff}').map(String::from) {
        // Most are the name of nothing here.
        let Ok(name) = fs::read_to_string(probe.path().join(&c).join("name")) else {
            continue;
        };
        found += 1;
        let input = format!("{c}/A.fs");
        let outputs = [output("A.fs", &[]), output("B.fs", &[("a", &input)])].concat();
        let on_disk = OnDisk::new(&format!("version = 1\ndirectory = {name:?}\n{outputs}"));
        on_disk.put(&format!("{name}/A.fs"), b"module Old\n");
        let errors = on_disk.refused(false);
        assert!(errors[0].starts_with(&format!("{input} is ")), "{errors:?}");
    }
    // A volume of macOS may tell a letter from its capital, and then has none of these.
    if cfg!(target_os = "macos") && probe.path().join("SS").exists() {
        assert!(found > 5, "{found}");
    }
}

/// What is no file is not read: a pipe has no end.
#[test]
fn an_input_that_is_no_file_is_refused() {
    let on_disk = OnDisk::new(&one_output());
    fs::remove_file(on_disk.path("one.fs")).unwrap();
    fs::create_dir(on_disk.path("one.fs")).unwrap();
    let errors = on_disk.refused(false);
    assert!(errors[0].contains("it is not a file"), "{errors:?}");
}

/// An output is a file as any other that a program makes, and nothing is left beside it.
#[test]
fn an_output_is_an_ordinary_file() {
    let on_disk = OnDisk::new(&one_output());
    assert_eq!(on_disk.run(false).errors, "");
    let mode = |path: &str| {
        fs::metadata(on_disk.path(path))
            .unwrap()
            .permissions()
            .mode()
    };
    assert_eq!(mode("Gen/A.fs"), mode("one.fs"));
    assert_eq!(fs::read_dir(on_disk.path("Gen")).unwrap().count(), 1);
}

/// Two that run at once each succeed, and leave every output whole.
#[test]
fn two_that_run_at_once_both_succeed() {
    let outputs: Vec<String> = (0..20)
        .map(|i| output(&format!("F{i}.fs"), &[("a", "one.fs")]))
        .collect();
    let manifest = format!("version = 1\ndirectory = \"Gen\"\n{}", outputs.concat());
    let on_disk = OnDisk::new(&manifest);
    std::thread::scope(|scope| {
        let runs: Vec<_> = (0..4).map(|_| scope.spawn(|| on_disk.run(false))).collect();
        for run in runs {
            assert_eq!(run.join().unwrap().errors, "");
        }
    });
    assert_eq!(on_disk.run(true), Done::default());
    assert_eq!(fs::read_dir(on_disk.path("Gen")).unwrap().count(), 20);
}

#[test]
fn arguments_are_read() {
    let parse = |arguments: &[&str]| Arguments::parse(arguments.iter().map(Into::into));
    let run = |check, manifest: &str| {
        let manifest = PathBuf::from(manifest);
        Ok(Arguments::Run(Run { check, manifest }))
    };
    assert_eq!(parse(&["a"]), run(false, "a"));
    assert_eq!(parse(&["a", "--check"]), run(true, "a"));
    assert_eq!(parse(&["--check", "a"]), run(true, "a"));
    assert_eq!(parse(&["--", "--check"]), run(false, "--check"));
    assert_eq!(parse(&["--help", "--no"]), Ok(Arguments::Help));
    assert_eq!(parse(&[]), Err(BadArguments::NoManifest));
    assert_eq!(parse(&["--check"]), Err(BadArguments::NoManifest));
    assert_eq!(
        parse(&["a", "b"]),
        Err(BadArguments::AnotherManifest("b".into()))
    );
    assert_eq!(
        parse(&["--chekc", "a"]),
        Err(BadArguments::NoOption("--chekc".into()))
    );
}
