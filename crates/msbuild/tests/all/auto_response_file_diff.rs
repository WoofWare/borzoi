//! Which file of switches MSBuild's command line adds to a build of a project
//! (`Directory.Build.rsp`, `MSBuild.rsp`), held to `dotnet msbuild` itself: the
//! evaluation runs under none of its switches, and declines the define list where
//! there is one (`ParsedProject::define_constants`).
//!
//! Each file of a tree sets a property to its own path, so that MSBuild says which
//! it read. The trees are a closed table: every subset of the places a search may
//! find one, then what may stand in a file's place, and the project reached
//! through a link.

#![cfg(unix)]

use std::path::PathBuf;
use std::time::Duration;

use borzoi_msbuild::observed::{Observer, host_fs};
use borzoi_msbuild::{AutoResponseFile, ProjectFile};
use borzoi_oracle_harness::msbuild_oracle::{BuildEnvironment, BuildInputs, msbuild_command};
use borzoi_spawn::BoundedCommand;
use borzoi_verdict::Verdict;
use tempfile::TempDir;

use crate::common::{self, parse_fsproj_with_imports};

/// The places, the project being `a/b/Demo.fsproj`.
const PLACES: [&str; 5] = [
    "a/b/MSBuild.rsp",
    "a/b/Directory.Build.rsp",
    "a/Directory.Build.rsp",
    "Directory.Build.rsp",
    // Which no search looks for.
    "a/MSBuild.rsp",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    File,
    Directory,
    /// A link to a file.
    Link,
}

#[derive(Clone, Debug)]
struct Case {
    entries: Vec<(&'static str, Entry)>,
    /// The project's directory, as the build and the evaluation name it.
    project_dir: &'static str,
}

fn cases() -> Vec<Case> {
    let of = |entries: Vec<(&'static str, Entry)>| Case {
        entries,
        project_dir: "a/b",
    };
    let mut cases: Vec<Case> = (0..1 << PLACES.len())
        .map(|subset: usize| {
            let places = PLACES.iter().enumerate();
            let chosen = places.filter(|(at, _)| subset >> at & 1 == 1);
            of(chosen.map(|(_, place)| (*place, Entry::File)).collect())
        })
        .collect();
    let above = ("Directory.Build.rsp", Entry::File);
    for place in ["a/b/MSBuild.rsp", "a/Directory.Build.rsp"] {
        for entry in [Entry::Directory, Entry::Link] {
            cases.push(of(vec![above, (place, entry)]));
        }
    }
    // Whether these are the names is the file system's to say.
    for place in ["a/b/msbuild.rsp", "a/directory.build.rsp"] {
        cases.push(of(vec![(place, Entry::File)]));
        cases.push(of(vec![above, (place, Entry::File)]));
    }
    // `linked` is `a/b`, and what lies above it is above the link.
    for place in ["a/Directory.Build.rsp", "Directory.Build.rsp"] {
        cases.push(Case {
            entries: vec![(place, Entry::File)],
            project_dir: "linked",
        });
    }
    cases
}

/// The path, relative to the tree, of the file the build reads, and of the one the
/// evaluation finds.
fn grade(case: &Case, environment: &BuildEnvironment) -> (Option<String>, Option<String>) {
    let tmp = TempDir::new().expect("a directory for the case");
    let root = host_fs::canonicalize(tmp.path()).expect("its real path");
    std::fs::create_dir_all(root.join("a/b")).expect("the project's directory");
    std::os::unix::fs::symlink(root.join("a/b"), root.join("linked")).expect("a link to it");
    std::fs::write(root.join("a/b/Demo.fsproj"), "<Project />").expect("the project");
    for (place, entry) in &case.entries {
        let path = root.join(place);
        let switch = format!("-p:Read={place}");
        match entry {
            Entry::File => std::fs::write(&path, switch).expect("a response file"),
            Entry::Directory => std::fs::create_dir(&path).expect("a directory"),
            Entry::Link => {
                let to = root.join(format!("{}.switches", place.replace('/', "-")));
                std::fs::write(&to, switch).expect("a response file");
                std::os::unix::fs::symlink(to, &path).expect("a link to it");
            }
        }
    }
    let project: PathBuf = root.join(case.project_dir).join("Demo.fsproj");

    let mut command = msbuild_command(&root, environment, &BuildInputs::new());
    command.args(["-nologo", "-getProperty:Read"]).arg(&project);
    let output = BoundedCommand::new(command)
        .timeout(Duration::from_secs(300))
        .run_ok(format_args!("the evaluation of {case:?}"));
    let theirs = String::from_utf8(output.stdout).expect("UTF-8");
    let theirs = Some(theirs.trim().to_string()).filter(|read| !read.is_empty());

    let parsed = parse_fsproj_with_imports(
        &ProjectFile::read(&project, &Observer::new()).expect("the project reads back"),
        &Default::default(),
        &common::oracle_environment(),
        None,
        None,
    )
    .expect("well-formed");
    let ours = match &parsed.auto_response_file {
        AutoResponseFile::Present(path) => {
            let text = host_fs::read_to_string(path).expect("the file found is read");
            let read = text.strip_prefix("-p:Read=").expect("one of the case's");
            Some(read.to_string())
        }
        // No SDK resolves here, so MSBuild's own directory is not known.
        AutoResponseFile::Unread => None,
        AutoResponseFile::Absent => panic!("{case:?}: absent beside an unknown MSBuild"),
    };
    assert_eq!(
        matches!(parsed.define_constants(), Verdict::Certain(_)),
        ours.is_none(),
        "{case:?}: the define list declines where there is a file"
    );
    (theirs, ours)
}

#[test]
fn the_file_msbuild_reads_is_the_one_found() {
    const WORKERS: usize = 6;
    let cases = cases();
    let environment = BuildEnvironment::inherited(std::env::vars());
    let graded: Vec<_> = std::thread::scope(|scope| {
        let (cases, environment) = (&cases, &environment);
        let workers: Vec<_> = (0..WORKERS)
            .map(|worker| {
                scope.spawn(move || {
                    let mine = cases.iter().skip(worker).step_by(WORKERS);
                    mine.map(|case| (case, grade(case, environment)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    let wrong: Vec<String> = graded
        .iter()
        .filter(|(_, (theirs, ours))| theirs != ours)
        .map(|(case, (theirs, ours))| format!("{case:?}: MSBuild {theirs:?}, ours {ours:?}"))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let reads = |place: &str| {
        graded
            .iter()
            .any(|(_, (read, _))| read.as_deref() == Some(place))
    };
    for place in &PLACES[..4] {
        assert!(reads(place), "MSBuild reads {place} in some tree");
    }
    assert!(!reads("a/MSBuild.rsp"));
}
