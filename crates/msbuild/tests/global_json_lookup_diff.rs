//! The `global.json` that governs a project directory, held to hostfxr's
//! choice.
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

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi_msbuild::find_global_json;
use borzoi_msbuild::observed::{Observer, host_fs};
use borzoi_oracle_harness::BoundedCommand;
use common::odd_entry::{self, Odd};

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

/// hostfxr walks up from its working directory as the kernel reports it,
/// every symlink resolved, so a project reached through a link is governed
/// by the `global.json` above its physical directory. For each way the
/// written path can reach it, each placement of `global.json` and each
/// content shape, from the linked directory: a file we name must be one
/// that exists, in the directory hostfxr found its file in (against which
/// `sdk.paths` resolve), finding none must be hostfxr finding none, and a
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
    let canonical = |p: &Path| host_fs::canonicalize(p).ok();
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
                if walks_disagree(&ours) == walks_agree(&project, &project) {
                    failures.push(format!(
                        "{case}: the walks {} but we answer {ours:?}",
                        if walks_agree(&project, &project) {
                            "agree"
                        } else {
                            "disagree"
                        }
                    ));
                }
                // A file either side names must exist, and the two agree
                // where they name a file in the same directory.
                let governing = |p: &Path| {
                    assert!(canonical(p).is_some(), "{case}: {p:?} names no file");
                    canonical(p.parent().expect("a global.json has a directory"))
                };
                match ours {
                    Ok(ours) => {
                        committed += 1;
                        let agree = match (&ours, &theirs) {
                            (None, None) => true,
                            (Some(ours), Some(theirs)) => governing(ours) == governing(theirs),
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
/// original one (`find_global_json_from`), and declines exactly where the two
/// walks disagree ([`walks_agree`]): with a `global.json` in each of `view/b`
/// and `real/b`, and with one only in `real/b`. A file it names lies in
/// `real/b`, where hostfxr found its file.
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
    for written_side in [true, false] {
        let case_dir = base.join(format!("written-{written_side}"));
        let real = case_dir.join("real");
        let view = case_dir.join("view");
        std::fs::create_dir_all(real.join("app")).unwrap();
        std::fs::create_dir_all(real.join("b")).unwrap();
        std::fs::create_dir_all(view.join("b")).unwrap();
        symlink(real.join("app"), view.join("link")).unwrap();
        std::fs::write(real.join("b").join("global.json"), "{}").unwrap();
        if written_side {
            std::fs::write(view.join("b").join("global.json"), "{}").unwrap();
        }
        let original = view.join("link").join("..").join("b");
        let collapsed = view.join("b");
        let ours = borzoi_msbuild::find_global_json_from(&collapsed, &original, &Observer::new());
        let theirs = hostfxr_found(&dotnet, &original, &trace);
        println!("written side {written_side}: ours {ours:?}, hostfxr found {theirs:?}");
        assert_eq!(
            theirs
                .as_deref()
                .and_then(|p| host_fs::canonicalize(p).ok()),
            host_fs::canonicalize(real.join("b").join("global.json")).ok(),
            "precondition: hostfxr walks from real/b"
        );
        assert_ne!(
            walks_disagree(&ours),
            walks_agree(&collapsed, &original),
            "written side {written_side}: the walks agree exactly where we do not decline: \
             we found {ours:?}"
        );
        if let Ok(ours) = ours {
            let ours = ours.and_then(|p| host_fs::canonicalize(p.parent().unwrap()).ok());
            assert_eq!(
                ours,
                host_fs::canonicalize(real.join("b")).ok(),
                "we name a file outside real/b"
            );
        }
    }
}
