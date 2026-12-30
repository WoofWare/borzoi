//! Check that we find the same `global.json` as the .NET host when we start
//! in a project's directory.
//!
//! hostfxr walks up from the working directory for a `global.json` and picks
//! the SDK by it, natively (`stat`, not CLR `File.Exists`). Its trace
//! (`COREHOST_TRACE`) names the file it found ("Found global.json [path]"),
//! so this asks `dotnet --version` from a project directory with one shape at
//! the project's `global.json` and a regular one (or none) a level up, and
//! holds `find_global_json` to the trace: a file we name must be the one
//! hostfxr found, and finding none must be hostfxr finding none. Where we
//! decline (`UndecidedGlobalJson`) we make no claim; the test prints what
//! hostfxr did, which is the measurement the decline rests on.
//!
//! A FIFO is not handed to hostfxr, whose read of it never returns; our side
//! alone is held to a decline there.
//!
//! Unix only: the shapes are links and special files.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi_msbuild::find_global_json;
use borzoi_msbuild::observed::{Observer, host_fs};
use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::odd_entry::{self, Odd};

/// What hostfxr's trace says it found walking up from `dir`.
fn hostfxr_found(dotnet: &Path, dir: &Path, trace: &Path) -> Option<PathBuf> {
    let mut cmd = Command::new(dotnet);
    cmd.current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", std::env::var_os("HOME").unwrap_or_default())
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .env("COREHOST_TRACE", "1")
        .env("COREHOST_TRACEFILE", trace)
        .arg("--version");
    // The CLI itself may fail on what hostfxr accepted; only the trace counts.
    let _ = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(120))
        .run();
    let text = host_fs::read_to_string(trace).expect("hostfxr writes its trace");
    std::fs::remove_file(trace).unwrap();
    text.lines().find_map(|line| {
        line.strip_prefix("Found global.json [")
            .and_then(|rest| rest.strip_suffix(']'))
            .map(PathBuf::from)
    })
}

/// What a case puts at the project's own `global.json`.
#[derive(Clone, Copy, Debug)]
enum Near {
    Absent,
    Regular,
    Odd(Odd),
}

#[test]
fn find_global_json_names_the_file_hostfxr_finds() {
    let dotnet = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    )
    .join("dotnet");
    let scratch = tempfile::TempDir::new().unwrap();
    let base = host_fs::canonicalize(scratch.path()).unwrap();
    let aside = base.join("aside");
    let trace = base.join("trace.txt");
    let mut nears = vec![Near::Absent, Near::Regular];
    nears.extend(Odd::ALL.iter().map(|&odd| Near::Odd(odd)));
    let mut failures = Vec::new();
    let mut committed = 0;
    for (index, near) in nears.iter().enumerate() {
        for outer_present in [true, false] {
            let outer = base.join(format!("case{index}-{outer_present}"));
            let project = outer.join("project");
            std::fs::create_dir_all(&project).unwrap();
            if outer_present {
                std::fs::write(outer.join("global.json"), "{}").unwrap();
            }
            let near_path = project.join("global.json");
            match near {
                Near::Absent => {}
                Near::Regular => std::fs::write(&near_path, "{}").unwrap(),
                Near::Odd(odd) => odd_entry::place(*odd, &near_path, "{}", &aside),
            }
            let case = format!("{near:?} with an outer global.json: {outer_present}");
            let ours = find_global_json(&project, &Observer::new());
            if matches!(near, Near::Odd(Odd::Fifo)) {
                assert!(
                    ours.is_err(),
                    "{case}: hostfxr's read of a FIFO never returns, so we must decline: {ours:?}"
                );
                continue;
            }
            let theirs = hostfxr_found(&dotnet, &project, &trace);
            println!("{case}: ours {ours:?}, hostfxr found {theirs:?}");
            // A decline (`UndecidedGlobalJson`) makes no claim.
            if let Ok(ours) = ours {
                committed += 1;
                // Above the scratch directory both walks meet the same
                // ancestors; within it, the files must agree.
                let theirs_here = theirs.filter(|p| p.starts_with(&base));
                let ours_here = ours.filter(|p| p.starts_with(&base));
                if ours_here != theirs_here {
                    failures.push(format!(
                        "{case}: we find {ours_here:?}, hostfxr {theirs_here:?}"
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        committed >= 6,
        "the sweep committed only {committed} answers"
    );
}

/// The resolver's agreement rule, modelled apart from it: the walk up from
/// `written` by its spelling and the walk up from the directory the kernel
/// resolves `physical_from` to reach a `global.json` entry in the same
/// directory, or both reach none. Where they do not, `find_global_json_from`
/// must decline (`Undecided::WalksDisagree`), whatever hostfxr found: the
/// written walk is what a reader handed the project's path as written meets,
/// and only hostfxr is graded.
fn walks_agree(written: &Path, physical_from: &Path) -> bool {
    let nearest = |start: &Path| {
        start
            .ancestors()
            .find(|dir| host_fs::symlink_metadata(dir.join("global.json")).is_ok())
            .map(Path::to_path_buf)
    };
    let physical = host_fs::canonicalize(physical_from).expect("the project directory resolves");
    match (nearest(written), nearest(&physical)) {
        (None, None) => true,
        (Some(a), Some(b)) => host_fs::canonicalize(a).ok() == host_fs::canonicalize(b).ok(),
        _ => false,
    }
}

/// Whether `ours` is the agreement rule's verdict: a lookup where the walks
/// agree (every fixture here is regular files or links to them), and the
/// rule's own decline, `Undecided::WalksDisagree`, where they do not.
fn rule_verdict<T: std::fmt::Debug>(
    ours: &Result<T, borzoi_msbuild::UndecidedGlobalJson>,
    agree: bool,
) -> bool {
    if agree {
        ours.is_ok()
    } else {
        walks_disagree(ours)
    }
}

/// Whether `ours` is the agreement rule's decline.
fn walks_disagree<T: std::fmt::Debug>(
    ours: &Result<T, borzoi_msbuild::UndecidedGlobalJson>,
) -> bool {
    matches!(
        ours,
        Err(borzoi_msbuild::UndecidedGlobalJson {
            reason: borzoi_msbuild::Undecided::WalksDisagree { .. },
            ..
        })
    )
}

/// How a project's written path reaches its physical directory `real/app`.
#[derive(Clone, Copy, Debug)]
enum Link {
    /// `view/app` is a link to `real/app`; `view` is a directory of its own.
    ProjectDirectory,
    /// `view` is a link to `real`, so `view/app` is `real/app`.
    Ancestor,
}

/// Where a symlink case puts `global.json`: on the written side above the
/// project (`view/`), on the physical side (`real/`), both, links on both
/// sides to one shared file (one file, two directories its `sdk.paths`
/// resolve against), in the project's own directory (one file, whichever way
/// it is reached), or in none.
#[derive(Clone, Copy, Debug)]
enum Placed {
    Written,
    Physical,
    Both,
    SharedLink,
    Project,
    Neither,
}

/// Whether `ours` names the `global.json` hostfxr's trace names as
/// `theirs`: by the same name, both resolve to the same file, and from the
/// same directory, since `sdk.paths` resolve against the directory the file
/// was found in, so two links to one shared file from different directories
/// differ. A path that resolves to nothing names no file, and agrees with
/// nothing.
fn same_global_json(ours: &Path, theirs: &Path) -> bool {
    let canonical = |p: &Path| host_fs::canonicalize(p).ok();
    let directory = |p: &Path| p.parent().and_then(canonical);
    match (canonical(ours), canonical(theirs)) {
        (Some(ours_file), Some(theirs_file)) => {
            ours.file_name() == theirs.file_name()
                && ours_file == theirs_file
                && directory(ours).is_some()
                && directory(ours) == directory(theirs)
        }
        _ => false,
    }
}

/// [`same_global_json`] holds the file as well as its directory: another
/// entry in the right directory, or a name that does not exist there, is not
/// the file, while the same entry reached through a linked directory is.
#[test]
fn the_named_global_json_is_compared_by_file_and_directory() {
    use std::os::unix::fs::symlink;
    let scratch = tempfile::TempDir::new().unwrap();
    let base = host_fs::canonicalize(scratch.path()).unwrap();
    let real = base.join("real");
    std::fs::create_dir_all(real.join("app")).unwrap();
    std::fs::write(real.join("global.json"), "{}").unwrap();
    symlink(&real, base.join("view")).unwrap();
    let found = real.join("global.json");
    assert!(same_global_json(&found, &found));
    assert!(!same_global_json(&real.join("app"), &found));
    assert!(!same_global_json(&real.join("missing.json"), &found));
    // Another name in the right directory is another entry, even one that
    // links to the file.
    symlink(&found, real.join("alias.json")).unwrap();
    assert!(!same_global_json(&real.join("alias.json"), &found));
    assert!(same_global_json(
        &base.join("view").join("global.json"),
        &found
    ));
    // One shared file, linked from two directories, is two entries.
    let other = base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    symlink(&found, other.join("global.json")).unwrap();
    assert!(!same_global_json(&other.join("global.json"), &found));
}

/// hostfxr walks up from its working directory as the kernel reports it,
/// every symlink resolved, so a project reached through a link is governed
/// by the `global.json` above its physical directory. For each way the
/// written path can reach it, each placement of `global.json` and each
/// content shape, from the linked directory: a file we name must be the file
/// hostfxr found, reached from the same directory ([`same_global_json`]),
/// finding none must be hostfxr finding none, and a
/// decline makes no claim against hostfxr. Independently of hostfxr, the
/// lookup declines exactly where the two walks disagree ([`walks_agree`]).
/// The declines where hostfxr found a file are printed, as their cost.
#[test]
fn find_global_json_names_the_file_hostfxr_finds_through_a_symlink() {
    use std::os::unix::fs::symlink;
    let dotnet = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    )
    .join("dotnet");
    let scratch = tempfile::TempDir::new().unwrap();
    let base = host_fs::canonicalize(scratch.path()).unwrap();
    let trace = base.join("trace.txt");
    let (mut failures, mut declined, mut committed) = (Vec::new(), Vec::new(), 0);
    let mut index = 0;
    for link in [Link::ProjectDirectory, Link::Ancestor] {
        for placed in [
            Placed::Written,
            Placed::Physical,
            Placed::Both,
            Placed::SharedLink,
            Placed::Project,
            Placed::Neither,
        ] {
            if matches!(link, Link::Ancestor)
                && matches!(placed, Placed::Written | Placed::Both | Placed::SharedLink)
            {
                // `view` is `real`: no written side apart from the physical.
                continue;
            }
            for content in [
                "{}",
                r#"{"sdk":{"version":"99.0.100","rollForward":"disable"}}"#,
            ] {
                index += 1;
                let case_dir = base.join(format!("case{index}"));
                let real = case_dir.join("real");
                let view = case_dir.join("view");
                std::fs::create_dir_all(real.join("app")).unwrap();
                match link {
                    Link::ProjectDirectory => {
                        std::fs::create_dir_all(&view).unwrap();
                        symlink(real.join("app"), view.join("app")).unwrap();
                    }
                    Link::Ancestor => symlink(&real, &view).unwrap(),
                }
                let written = match placed {
                    Placed::Written | Placed::Both => vec![view.join("global.json")],
                    _ => Vec::new(),
                };
                let physical = match placed {
                    Placed::Physical | Placed::Both => vec![real.join("global.json")],
                    Placed::Project => vec![real.join("app").join("global.json")],
                    _ => Vec::new(),
                };
                for file in written.iter().chain(&physical) {
                    std::fs::write(file, content).unwrap();
                }
                if matches!(placed, Placed::SharedLink) {
                    let shared = case_dir.join("shared.json");
                    std::fs::write(&shared, content).unwrap();
                    symlink(&shared, view.join("global.json")).unwrap();
                    symlink(&shared, real.join("global.json")).unwrap();
                }
                let project = view.join("app");
                let case = format!("{link:?}, global.json {placed:?}, {content}");
                let ours = find_global_json(&project, &Observer::new());
                let theirs = hostfxr_found(&dotnet, &project, &trace)
                    .filter(|p| p.starts_with(&base) || p.starts_with(&case_dir));
                println!("{case}: ours {ours:?}, hostfxr found {theirs:?}");
                let agree = walks_agree(&project, &project);
                if !rule_verdict(&ours, agree) {
                    failures.push(format!(
                        "{case}: the walks {} but we answer {ours:?}",
                        if agree { "agree" } else { "disagree" }
                    ));
                }
                match ours {
                    Ok(ours) => {
                        committed += 1;
                        let agree = match (&ours, &theirs) {
                            (None, None) => true,
                            (Some(ours), Some(theirs)) => same_global_json(ours, theirs),
                            _ => false,
                        };
                        if !agree {
                            failures.push(format!("{case}: we find {ours:?}, hostfxr {theirs:?}"));
                        }
                    }
                    Err(_) if theirs.is_some() => declined.push(case),
                    Err(_) => {}
                }
            }
        }
    }
    println!(
        "symlinked projects: {committed} committed; declined where hostfxr found one:\n  {}",
        declined.join("\n  ")
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        committed >= 6,
        "the sweep committed only {committed} answers"
    );
}

/// A project directory written with a `..` that climbs out of a symlink
/// (`view/link/../b`, `view/link` linking to `real/app`) is `real/b` to the
/// host, which starts there; collapsing the `..` by spelling gives `view/b`.
/// Discovery walks the collapsed spelling and the physical directory of the
/// original one (`find_global_json_from`). For every subset of the three
/// places a `global.json` can govern either walk (`view/b`, `real/b`, and the
/// case directory above both), the lookup gives the agreement rule's verdict
/// ([`walks_agree`], [`rule_verdict`]), and a file it names is the file
/// hostfxr, started in the original directory, found ([`same_global_json`]).
#[test]
fn a_dotdot_out_of_a_link_is_walked_from_the_physical_directory() {
    use std::os::unix::fs::symlink;
    let dotnet = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT is set; run under nix develop"),
    )
    .join("dotnet");
    let scratch = tempfile::TempDir::new().unwrap();
    let base = host_fs::canonicalize(scratch.path()).unwrap();
    let trace = base.join("trace.txt");
    let (mut failures, mut committed) = (Vec::new(), 0);
    for placed in 0..8u8 {
        let case_dir = base.join(format!("placed-{placed}"));
        let real = case_dir.join("real");
        let view = case_dir.join("view");
        std::fs::create_dir_all(real.join("app")).unwrap();
        std::fs::create_dir_all(real.join("b")).unwrap();
        std::fs::create_dir_all(view.join("b")).unwrap();
        symlink(real.join("app"), view.join("link")).unwrap();
        let places = [view.join("b"), real.join("b"), case_dir.clone()];
        for (bit, dir) in places.iter().enumerate() {
            if placed & (1 << bit) != 0 {
                std::fs::write(dir.join("global.json"), "{}").unwrap();
            }
        }
        let original = view.join("link").join("..").join("b");
        let collapsed = view.join("b");
        let ours = borzoi_msbuild::find_global_json_from(&collapsed, &original, &Observer::new());
        let theirs = hostfxr_found(&dotnet, &original, &trace).filter(|p| p.starts_with(&base));
        let case = format!(
            "global.json in {:?}",
            places
                .iter()
                .enumerate()
                .filter(|(bit, _)| placed & (1 << bit) != 0)
                .map(|(_, d)| d.strip_prefix(&case_dir).unwrap().to_path_buf())
                .collect::<Vec<_>>()
        );
        println!("{case}: ours {ours:?}, hostfxr found {theirs:?}");
        let agree = walks_agree(&collapsed, &original);
        if !rule_verdict(&ours, agree) {
            failures.push(format!(
                "{case}: the walks {} but we answer {ours:?}",
                if agree { "agree" } else { "disagree" }
            ));
        }
        if let Ok(ours) = ours {
            committed += 1;
            let agree = match (&ours, &theirs) {
                (None, None) => true,
                (Some(ours), Some(theirs)) => same_global_json(ours, theirs),
                _ => false,
            };
            if !agree {
                failures.push(format!("{case}: we find {ours:?}, hostfxr {theirs:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // The agreeing subsets: none anywhere, and only the case directory.
    assert_eq!(
        committed, 2,
        "the walks agree on two subsets, and each commits"
    );
}
