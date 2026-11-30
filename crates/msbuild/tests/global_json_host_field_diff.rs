//! Differential: which SDK a `global.json`'s `sdk` block makes the .NET host
//! run, against [`parse_global_json`] and [`running_sdk_dir`], for every
//! field the block can carry.
//!
//! The host reads five `sdk` fields, by their exact case: `version`,
//! `rollForward`, `allowPrerelease`, `paths` and `errorMessage`. A value of a
//! kind it does not take for one of them makes it discard the whole file and
//! run its default SDK; a field of any other name, a case variant included,
//! it ignores; of two occurrences of a key it reads the first. So this runs
//! `dotnet --version` from a directory whose `global.json` pins an SDK other
//! than the host's default, with one more field added: each of the five
//! names, in four casings, and an unknown one, each of every JSON value kind,
//! and each hostile property value of `value::alphabet()` as the text of an
//! `errorMessage`. The pin's own fields (`version`, `rollForward`,
//! `allowPrerelease` and `paths`) are each present or not, for every name, and
//! the field under test goes before them, which the host reads first of a
//! repeated key, or after them: so each field's own kinds are read, a case
//! variant is read with and without the exact name it might shadow, and no
//! field's check stands behind another's presence or order. The host's pick is read from hostfxr's trace ("SDK path resolved
//! to [...]"), so a CLI that fails after the host resolved an SDK still
//! counts as that SDK, and none resolved is none.
//!
//! Certain-implies-exact: where we parse the file and select an SDK, the host
//! must run that SDK. Where the host runs the pinned SDK, we must select it:
//! it honoured the file, and declining a file the host honours is no claim
//! we make here. Where the host discards the file, a parse error is the
//! decline (#1241's `errorMessage` case).

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi_msbuild::observed::{Observer, host_fs};
use borzoi_msbuild::{SdkPathEntry, SdkResolveError, parse_global_json, running_sdk_dir};
use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::hostile::{Dimension, coverage, value};

/// The hostile values the sweep does not draw.
const EXCLUDED: &[(Dimension, &str)] = &[(
    Dimension::OverwrittenLater,
    "an `errorMessage` is one string, which no later write puts back",
)];

/// The `sdk` field names the host reads, by their exact case.
const FIELDS: &[&str] = &[
    "version",
    "rollForward",
    "allowPrerelease",
    "paths",
    "errorMessage",
];

/// A JSON value of every kind, and a `paths` array the host takes.
const KINDS: &[&str] = &[
    r#""x""#,
    r#""""#,
    "null",
    "true",
    "false",
    "1",
    "[]",
    "{}",
    r#"["$host$"]"#,
];

/// `text` as a JSON string literal.
fn json_string(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What hostfxr's trace says, from the start of a line, where it resolves an
/// SDK: the directory follows, in brackets.
const RESOLVED: &str = "SDK path resolved to [";

/// What hostfxr's trace says where it resolves no SDK (for `"paths": []`, or
/// a pin no root holds).
const NO_SDK: &str = "The command could not be loaded, possibly because:";

/// What hostfxr's trace says where it discards a `global.json`'s SDK settings
/// (after "Invalid global.json"), and runs its default.
const DISCARDED: &str = "Ignoring SDK settings in global.json";

/// What hostfxr made of a `global.json`.
#[derive(Debug)]
struct HostAnswer {
    /// The SDK it resolved, or `None` where it says it resolved none.
    pick: Option<String>,
    /// Whether it took the file's SDK settings, rather than discarding them.
    accepted: bool,
}

/// What hostfxr makes of the `global.json` in `dir` running `dotnet --version`
/// there, read from its trace: the SDK it resolves, or none where the trace
/// says so ([`NO_SDK`]), and whether it took the file's settings
/// ([`DISCARDED`]).
fn host_runs(root: &Path, dir: &Path, trace: &Path) -> HostAnswer {
    let mut cmd = Command::new(root.join("dotnet"));
    cmd.current_dir(dir).env_clear();
    for var in ["PATH", "HOME", "TMPDIR"] {
        if let Some(value) = std::env::var_os(var) {
            cmd.env(var, value);
        }
    }
    cmd.env("DOTNET_ROOT", root)
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .env("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1")
        .env("COREHOST_TRACE", "1")
        .env("COREHOST_TRACEFILE", trace)
        .arg("--version");
    // The CLI may fail after the host resolved, so its exit status counts for
    // nothing, and only the trace counts; but a child killed at its deadline
    // may not have traced its pick, so it fails the oracle.
    BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(120))
        .run()
        .expect("dotnet --version finishes before its deadline");
    let text = host_fs::read_to_string(trace).expect("hostfxr writes its trace");
    std::fs::remove_file(trace).unwrap();
    // The outcome is the first line, from its start, that names an SDK
    // resolved or none; a trace that says neither is no answer, and fails the
    // oracle. Whether the settings were taken is read from the resolution
    // before it alone: where no SDK resolves, the host prints the file's
    // `errorMessage` after the outcome (indented), and that text is the
    // file's, not the host's.
    let lines: Vec<&str> = text.lines().collect();
    let outcome = lines
        .iter()
        .position(|line| line.starts_with(RESOLVED) || line.starts_with(NO_SDK))
        .unwrap_or_else(|| {
            panic!(
                "an inconclusive hostfxr trace in {}:\n{text}",
                dir.display()
            )
        });
    let accepted = !lines[..outcome]
        .iter()
        .any(|line| line.starts_with(DISCARDED));
    let pick = lines[outcome]
        .strip_prefix(RESOLVED)
        .and_then(|rest| rest.strip_suffix(']'))
        .map(|resolved| {
            Path::new(resolved)
                .file_name()
                .and_then(|name| name.to_str())
                .expect("a resolved SDK directory has a name")
                .to_owned()
        });
    HostAnswer { pick, accepted }
}

/// What we make of `text` as the `global.json` in `dir` of an install at
/// `root`.
#[derive(Debug, PartialEq, Eq)]
enum Ours {
    /// We refuse the file: no claim.
    Decline,
    /// We select this SDK, or find none: the first of the file's roots an SDK
    /// the spec admits is installed in, as the LSP's discovery walks them
    /// (`$host$` is `root`, a relative entry is joined to `dir`).
    Selected(Option<String>),
}

fn we_select(root: &Path, dir: &Path, text: &str) -> Ours {
    let Ok(parsed) = parse_global_json(text) else {
        return Ours::Decline;
    };
    // A file with no `sdk` block pins nothing: the host's default, as the
    // LSP's discovery reads it.
    let mut settings = parsed.sdk.unwrap_or_default();
    let roots: Vec<PathBuf> = match settings.paths.take() {
        None => vec![root.to_path_buf()],
        Some(entries) => entries
            .into_iter()
            .map(|entry| match entry {
                SdkPathEntry::Host => root.to_path_buf(),
                SdkPathEntry::Relative(relative) => dir.join(relative),
            })
            .collect(),
    };
    let spec = settings.into_spec(true);
    for root in &roots {
        match running_sdk_dir(root, Some(&spec), &Observer::default()) {
            Ok(selected) => {
                let Some(name) = selected.file_name().and_then(|n| n.to_str()) else {
                    return Ours::Decline;
                };
                return Ours::Selected(Some(name.to_owned()));
            }
            Err(SdkResolveError::NotFound | SdkResolveError::VersionNotSatisfied { .. }) => {}
            Err(SdkResolveError::UnsupportedLayout { .. }) => return Ours::Decline,
        }
    }
    Ours::Selected(None)
}

/// The devshell's corpus root, the SDK its host runs by default, and the pin:
/// an installed release SDK other than the default, so that honouring a file
/// and discarding it run different SDKs.
fn setup() -> (PathBuf, String, String) {
    let root = std::env::var_os("BORZOI_DOTNET_ROOT_SDK11")
        .map(PathBuf::from)
        .expect("BORZOI_DOTNET_ROOT_SDK11 is not set; run under nix develop");
    let tmp = tempfile::TempDir::new().unwrap();
    let trace_dir = tempfile::TempDir::new().unwrap();
    let trace = trace_dir.path().join("host.trace");
    std::fs::write(tmp.path().join("global.json"), "{}").unwrap();
    let default = host_runs(&root, tmp.path(), &trace)
        .pick
        .expect("the host runs an SDK by default");
    let mut installed: Vec<String> = host_fs::read_dir(root.join("sdk"))
        .expect("the corpus root has an sdk directory")
        .map(|entry| {
            entry
                .expect("sdk entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name != &default && !name.contains('-'))
        .collect();
    installed.sort();
    let pin = installed
        .first()
        .cloned()
        .expect("an installed release SDK other than the host's default");
    (root, default, pin)
}

/// The `sdk` blocks of the sweep, each with the hostile dimensions of what it
/// draws.
///
/// The field under test is each of the five names and an unknown one, by its
/// exact case and (when `every_name`) every other casing, holding each value
/// of [`KINDS`] and each field's own valid values (the pin, `latestMajor`).
/// It stands beside a subset of the companion fields (each of the five the
/// host reads, at a value it takes: the pin, `disable`, `false`, `paths` at
/// the host's own root, which selects as no `paths` does, and an
/// `errorMessage`): every subset when `every_subset`, else all of them or
/// none. It goes before them, where the
/// host and the parser read it first of a repeated key, or after them. With
/// every name and every subset, no field's reading stands behind another's
/// presence or order. Two occurrences of `errorMessage` follow, and, when
/// `hostile`, each hostile property value as an `errorMessage`'s text.
fn cases(
    pin: &str,
    every_name: bool,
    every_subset: bool,
    hostile: bool,
) -> Vec<(String, BTreeSet<Dimension>)> {
    let pin_fields = [
        format!(r#""version":"{pin}""#),
        r#""rollForward":"disable""#.to_owned(),
        r#""allowPrerelease":false"#.to_owned(),
        r#""paths":["$host$"]"#.to_owned(),
        r#""errorMessage":"Install the pinned SDK""#.to_owned(),
    ];
    let all = (1u32 << pin_fields.len()) - 1;
    let subsets: Vec<u32> = if every_subset {
        (0..=all).collect()
    } else {
        vec![0, all]
    };
    let kinds: Vec<String> = KINDS
        .iter()
        .map(|kind| (*kind).to_owned())
        .chain([format!(r#""{pin}""#), r#""latestMajor""#.to_owned()])
        .collect();
    let mut out: Vec<(String, BTreeSet<Dimension>)> = Vec::new();
    for field in FIELDS.iter().chain(&["foo"]) {
        let capitalised = {
            let mut c = field.chars();
            c.next()
                .map(|first| first.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        };
        let mut names = vec![field.to_string()];
        if every_name {
            names.extend([
                capitalised,
                field.to_ascii_lowercase(),
                field.to_ascii_uppercase(),
            ]);
        }
        names.sort();
        names.dedup();
        for name in names {
            for kind in &kinds {
                let tested = format!(r#""{name}":{kind}"#);
                for &subset in &subsets {
                    let base: Vec<String> = pin_fields
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| subset & (1 << i) != 0)
                        .map(|(_, f)| f.clone())
                        .collect();
                    let positions: &[bool] = if base.is_empty() {
                        &[true]
                    } else {
                        &[true, false]
                    };
                    for &before in positions {
                        let mut fields = base.clone();
                        if before {
                            fields.insert(0, tested.clone());
                        } else {
                            fields.push(tested.clone());
                        }
                        out.push((fields.join(","), BTreeSet::new()));
                    }
                }
            }
        }
    }
    // Two occurrences of `errorMessage`, each order of a kind the host takes
    // and one it refuses, or of two it takes.
    for (first, second) in [
        (r#""x""#, "true"),
        ("true", r#""x""#),
        ("null", "1"),
        ("1", "null"),
    ] {
        out.push((
            format!(
                r#""version":"{pin}","rollForward":"disable","errorMessage":{first},"errorMessage":{second}"#
            ),
            BTreeSet::new(),
        ));
    }
    // An `errorMessage` that spells each of the trace lines the oracle reads,
    // where no SDK resolves, so that the host prints it, and where the pin
    // resolves.
    for marker in [
        RESOLVED.to_owned() + "/elsewhere/sdk/1.0.100]",
        NO_SDK.to_owned(),
        DISCARDED.to_owned()
            + ": the latest installed .NET SDK (including prereleases) will be used",
    ] {
        let message = json_string(&marker);
        for companions in [r#""paths":[]"#.to_owned(), format!(r#""version":"{pin}""#)] {
            out.push((
                format!(r#"{companions},"errorMessage":{message}"#),
                BTreeSet::new(),
            ));
        }
    }
    if hostile {
        let excluded: BTreeSet<Dimension> = EXCLUDED.iter().map(|(d, _)| *d).collect();
        for entry in value::alphabet().entries() {
            if excluded.contains(&entry.dimension) {
                continue;
            }
            let message = json_string(&entry.value.render("x"));
            out.push((
                format!(r#""version":"{pin}","rollForward":"disable","errorMessage":{message}"#),
                BTreeSet::from([entry.dimension]),
            ));
        }
    }
    out
}

/// Each case's host answer and our reading, the host asked on a bounded pool,
/// each worker in a directory of its own; we decide in that same directory,
/// which a relative `paths` entry is joined to. Every case is graded: we
/// select (an SDK or none) exactly where the host took the file's settings,
/// and what we select is what it picked. Returns how many the host
/// took and we committed, with the outcome of each case.
fn grade(
    root: &Path,
    cases: &[(String, BTreeSet<Dimension>)],
) -> (usize, usize, Vec<&'static str>) {
    const WORKERS: usize = 8;
    let texts: Vec<String> = cases
        .iter()
        .map(|(block, _)| format!(r#"{{"sdk":{{{block}}}}}"#))
        .collect();
    let answers: Vec<(HostAnswer, Ours)> = std::thread::scope(|scope| {
        let workers: Vec<_> = texts
            .chunks(texts.len().div_ceil(WORKERS))
            .map(|chunk| {
                scope.spawn(move || {
                    let dir = tempfile::TempDir::new().unwrap();
                    let trace_dir = tempfile::TempDir::new().unwrap();
                    let trace = trace_dir.path().join("host.trace");
                    chunk
                        .iter()
                        .map(|text| {
                            std::fs::write(dir.path().join("global.json"), text).unwrap();
                            (
                                host_runs(root, dir.path(), &trace),
                                we_select(root, dir.path(), text),
                            )
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("a sweep worker panicked"))
            .collect()
    });
    let (mut honoured, mut committed) = (0usize, 0usize);
    let mut outcomes = Vec::with_capacity(cases.len());
    let mut violations = Vec::new();
    for (text, (theirs, ours)) in texts.iter().zip(&answers) {
        outcomes.push(if matches!(ours, Ours::Selected(_)) {
            "commit"
        } else {
            "decline"
        });
        // We select exactly where the host takes the file's settings: a
        // selection where it discards them agrees with its default only by
        // coincidence.
        honoured += usize::from(theirs.accepted);
        if theirs.accepted != matches!(ours, Ours::Selected(_)) {
            violations.push(format!(
                "{text}: the host {} the file's settings (and runs {:?}), we make {ours:?}",
                if theirs.accepted { "takes" } else { "discards" },
                theirs.pick
            ));
        }
        if let Ours::Selected(selected) = ours {
            committed += 1;
            if *selected != theirs.pick {
                violations.push(format!(
                    "{text}: we select {selected:?}, the host runs {:?}",
                    theirs.pick
                ));
            }
        }
    }
    eprintln!(
        "global.json sdk fields: {} cases, the host takes {honoured}, we commit {committed}",
        cases.len()
    );
    assert!(
        violations.is_empty(),
        "{} violations:\n{}",
        violations.len(),
        violations.join("\n")
    );
    assert!(
        honoured > 0 && honoured < cases.len(),
        "the sweep separates nothing"
    );
    (honoured, committed, outcomes)
}

/// The five names by their exact case and an unknown one, each value kind
/// and valid value, beside all of the pin's own fields or none of them,
/// before and after: the regression for #1241's `errorMessage` and its
/// neighbours, in the crate's ordinary test run.
#[test]
fn each_sdk_field_is_honoured_exactly_when_the_host_honours_it() {
    let (root, _, pin) = setup();
    grade(&root, &cases(&pin, false, false, false));
}

/// [`each_sdk_field_is_honoured_exactly_when_the_host_honours_it`] over every
/// casing of every name and every subset of the pin's own fields, with the
/// hostile property values as an `errorMessage`'s text: thousands of host
/// launches, so ignored by `cargo test` and run by the crate's CI sweep
/// (`tools/ci/corpus-sweeps.sh msbuild-corpus`).
#[test]
#[ignore = "launches the host thousands of times; tools/ci/corpus-sweeps.sh msbuild-corpus runs it"]
fn every_sdk_field_shape_is_honoured_exactly_when_the_host_honours_it() {
    let (root, _, pin) = setup();
    let cases = cases(&pin, true, true, true);
    let census = coverage::open(
        "crates/msbuild/tests/global_json_host_field_diff.rs",
        "global_json_fields",
        EXCLUDED,
    );
    let (_, _, outcomes) = grade(&root, &cases);
    for ((_, hostile), outcome) in cases.iter().zip(outcomes) {
        census.reached(hostile, outcome);
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test \
         global_json_host_field_diff -- --ignored",
    );
}
