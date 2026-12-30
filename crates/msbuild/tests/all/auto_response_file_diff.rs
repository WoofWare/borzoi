//! The files of switches MSBuild's command line adds to a build of a project
//! (`Directory.Build.rsp`, `MSBuild.rsp`), held to `dotnet msbuild` itself: the
//! evaluation runs under none of their switches, and declines the define list where
//! there is one (`ParsedProject::define_constants`). It reports one of those
//! MSBuild reads, which may be two.
//!
//! Each file of a tree sets a property of its own, so that MSBuild says which it
//! read. The trees are a closed table: every subset of the places a search may
//! find one, then what may stand in a file's place, and the project reached
//! through a link.
//!
//! A build of a solution looks beside the solution. One in a directory above the
//! project may hold it, so a `MSBuild.rsp` there declines the list too
//! ([`a_build_of_a_solution_above_the_project_reads_none_that_goes_unseen`]).

#![cfg(unix)]

use std::collections::BTreeSet;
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
const PLACES: [&str; 6] = [
    "a/b/MSBuild.rsp",
    "a/b/Directory.Build.rsp",
    "a/Directory.Build.rsp",
    "Directory.Build.rsp",
    // Which only a build of a solution beside it reads.
    "a/MSBuild.rsp",
    "MSBuild.rsp",
];
/// How many of [`PLACES`] a build of the project looks in: the first.
const PROJECTS_OWN: usize = 4;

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

/// The property the file of entry `at` of a case sets.
fn marker(at: usize) -> String {
    format!("Read{at}")
}

/// The files the build of the project reads, and the one the evaluation finds, each by its place in
/// the tree.
fn grade(
    case: &Case,
    environment: &BuildEnvironment,
) -> (BTreeSet<&'static str>, Option<&'static str>) {
    let tmp = TempDir::new().expect("a directory for the case");
    let root = host_fs::canonicalize(tmp.path()).expect("its real path");
    std::fs::create_dir_all(root.join("a/b")).expect("the project's directory");
    std::os::unix::fs::symlink(root.join("a/b"), root.join("linked")).expect("a link to it");
    std::fs::write(root.join("a/b/Demo.fsproj"), "<Project />").expect("the project");
    for (at, (place, entry)) in case.entries.iter().enumerate() {
        let path = root.join(place);
        let switch = format!("-p:{}=yes", marker(at));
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
    // The last is no file's, so that MSBuild is asked for two or more, which it
    // answers in JSON.
    let asked: Vec<String> = (0..=case.entries.len() + 1).map(marker).collect();
    command
        .args(["-nologo", &format!("-getProperty:{}", asked.join(","))])
        .arg(&project);
    let output = BoundedCommand::new(command)
        .timeout(Duration::from_secs(300))
        .run_ok(format_args!("the evaluation of {case:?}"));
    let theirs: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("the properties are JSON");
    let is_read = |at: usize| match theirs["Properties"][marker(at)].as_str() {
        Some("yes") => true,
        Some("") => false,
        other => panic!("{case:?}: {other:?}"),
    };
    let places = case.entries.iter().enumerate();
    let theirs = places
        .filter(|(at, _)| is_read(*at))
        .map(|(_, (place, _))| *place)
        .collect();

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
            let mut places = case.entries.iter().enumerate();
            let (_, (place, _)) = places
                .find(|(at, _)| text == format!("-p:{}=yes", marker(*at)))
                .expect("one of the case's");
            Some(*place)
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
fn a_file_is_found_where_msbuild_reads_one_and_is_one_it_reads() {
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
        .filter(|(_, (theirs, ours))| match ours {
            Some(ours) => !theirs.contains(ours) && !PLACES[PROJECTS_OWN..].contains(ours),
            None => !theirs.is_empty(),
        })
        .map(|(case, (theirs, ours))| format!("{case:?}: MSBuild {theirs:?}, ours {ours:?}"))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let reads = |place: &str| graded.iter().any(|(_, (read, _))| read.contains(place));
    for (at, place) in PLACES.iter().enumerate() {
        assert_eq!(
            reads(place),
            at < PROJECTS_OWN,
            "whether MSBuild reads {place}"
        );
    }
    let both = graded.iter().any(|(_, (read, _))| read.len() == 2);
    assert!(both, "MSBuild reads two files of some tree");
}

#[test]
fn a_build_of_a_solution_above_the_project_reads_none_that_goes_unseen() {
    let environment = BuildEnvironment::inherited(std::env::vars());
    let mut read = BTreeSet::new();
    for beside in ["a", ""] {
        for place in PLACES {
            let tmp = TempDir::new().expect("a directory for the case");
            let root = host_fs::canonicalize(tmp.path()).expect("its real path");
            std::fs::create_dir_all(root.join("a/b")).expect("the project's directory");
            let project = root.join("a/b/Demo.fsproj");
            let text = "<Project><Target Name=\"Show\"><WriteLinesToFile \
                        File=\"$(MSBuildThisFileDirectory)read.txt\" Lines=\"[$(Read)]\" /></Target>\
                        </Project>";
            std::fs::write(&project, text).expect("the project");
            std::fs::write(root.join(place), "-p:Read=yes").expect("a response file");
            let solution = root.join(beside).join("App.slnx");
            let to_it = project
                .strip_prefix(root.join(beside))
                .expect("it is below");
            let text = format!(
                "<Solution><Project Path=\"{}\" /></Solution>",
                to_it.display()
            );
            std::fs::write(&solution, text).expect("the solution");

            let mut command = msbuild_command(&root, &environment, &BuildInputs::new());
            command.args(["-nologo", "-t:Show"]).arg(&solution);
            BoundedCommand::new(command)
                .timeout(Duration::from_secs(300))
                .run_ok(format_args!("the build of {}", solution.display()));
            let shown = host_fs::read_to_string(root.join("a/b/read.txt")).expect("its answer");
            let is_read = match shown.trim() {
                "[yes]" => true,
                "[]" => false,
                other => panic!("{other}"),
            };
            let parsed = parse_fsproj_with_imports(
                &ProjectFile::read(&project, &Observer::new()).expect("the project reads back"),
                &Default::default(),
                &common::oracle_environment(),
                None,
                None,
            )
            .expect("well-formed");
            let certain = matches!(parsed.define_constants(), Verdict::Certain(_));
            assert!(
                !(is_read && certain),
                "a build of {} reads {place}, and the list is certain",
                solution.display()
            );
            if is_read {
                read.insert(place);
            }
        }
    }
    assert!(
        PLACES[PROJECTS_OWN..]
            .iter()
            .all(|place| read.contains(place))
    );
}
