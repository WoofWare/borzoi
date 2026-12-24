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
//!
//! The version dimension ([`version_spellings`]) spells the pin every way a
//! version can be misspelt. There a decline where the host honours the file
//! is allowed ([`Declines::Allowed`]): the host gives some spellings meanings
//! no SDK resolution models (a component past 2³² wraps; one past 2⁶⁴ parses
//! to a value it then matches nothing by; build metadata takes part in an
//! exact match), and declining them is sound. A selection where the host
//! discards the file is still a violation, and so is a selection of another
//! SDK.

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

/// The hostile values the version dimension does not draw.
const VERSION_EXCLUDED: &[(Dimension, &str)] = &[(
    Dimension::OverwrittenLater,
    "an `sdk.version` is one string, which no later write puts back",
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

/// What hostfxr's trace says, from the start of a line, where it refuses a
/// `global.json`: the file's path follows, and only then, on later lines,
/// any of the file's text it echoes (a version it refuses).
const INVALID: &str = "Invalid global.json [";

/// What hostfxr's trace says, from the start of a line, once it has read a
/// `global.json` whose settings it uses, before it echoes any of the file's
/// text (the `paths` it searches, an `errorMessage`). It says the same after
/// [`INVALID`] for a file it discards, with the default settings.
const RESOLVING: &str = "Resolving SDKs with version = '";

/// What hostfxr made of a `global.json`.
#[derive(Debug)]
struct HostAnswer {
    /// The SDK it resolved, or `None` where it says it resolved none.
    pick: Option<String>,
    /// Whether it took the file's SDK settings, rather than discarding them.
    accepted: bool,
}

/// What hostfxr makes of the `global.json` in `dir` running `dotnet --version`
/// there, read from its trace by [`read_trace`].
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
    read_trace(&text).unwrap_or_else(|why| {
        panic!(
            "an inconclusive hostfxr trace in {} ({why}):\n{text}",
            dir.display()
        )
    })
}

/// What hostfxr made of a `global.json`, read from its trace `text`, or why
/// the trace says nothing conclusive.
///
/// The file's own text reaches the trace and can spell any line, so only
/// lines the host writes before it echoes any of that text decide. Of
/// [`INVALID`] and [`RESOLVING`], whichever starts a line first is the host's
/// own: it refuses a file before it echoes the version it refuses, and it
/// echoes `paths` and an `errorMessage` only after it says it resolves with
/// the file's settings. So `accepted` is whether [`RESOLVING`] comes first.
/// The pick is the first line after that [`RESOLVING`] line that names an SDK
/// resolved ([`RESOLVED`]) or none ([`NO_SDK`]). A `paths` entry is echoed
/// before the outcome and could spell one; no grid case writes one with a
/// line break. A trace with no deciding line or no outcome after it fails the
/// oracle.
fn read_trace(text: &str) -> Result<HostAnswer, &'static str> {
    let lines: Vec<&str> = text.lines().collect();
    let decided = lines
        .iter()
        .position(|line| line.starts_with(INVALID) || line.starts_with(RESOLVING))
        .ok_or("no line says whether the host takes the file")?;
    let accepted = lines[decided].starts_with(RESOLVING);
    let resolving = decided
        + lines[decided..]
            .iter()
            .position(|line| line.starts_with(RESOLVING))
            .ok_or("no line says the host resolves")?;
    let outcome = lines[resolving..]
        .iter()
        .find(|line| line.starts_with(RESOLVED) || line.starts_with(NO_SDK))
        .ok_or("no line names the outcome")?;
    let pick = outcome
        .strip_prefix(RESOLVED)
        .and_then(|rest| rest.strip_suffix(']'))
        .map(|resolved| {
            Path::new(resolved)
                .file_name()
                .and_then(|name| name.to_str())
                .expect("a resolved SDK directory has a name")
                .to_owned()
        });
    Ok(HostAnswer { pick, accepted })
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
/// and discarding it run different SDKs. The default must be a prerelease: else
/// `allowPrerelease` moves no pick, and a resolver that ignored it would pass.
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
    std::fs::write(
        tmp.path().join("global.json"),
        r#"{"sdk":{"allowPrerelease":false}}"#,
    )
    .unwrap();
    assert_ne!(
        host_runs(&root, tmp.path(), &trace).pick.as_ref(),
        Some(&default),
        "the root's newest SDK must be a prerelease, for `allowPrerelease` to decide anything"
    );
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
    // on its first line and on its second, where no SDK resolves, so that the
    // host prints it, and where the pin resolves.
    for marker in trace_markers() {
        for spelt in [marker.clone(), format!("first\n{marker}")] {
            let message = json_string(&spelt);
            for companions in [r#""paths":[]"#.to_owned(), format!(r#""version":"{pin}""#)] {
                out.push((
                    format!(r#"{companions},"errorMessage":{message}"#),
                    BTreeSet::new(),
                ));
            }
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

/// Each line of the host's trace that says whether it takes a file or what
/// it runs ([`RESOLVED`], [`NO_SDK`], [`DISCARDED`], [`INVALID`],
/// [`RESOLVING`]), as the host writes it.
fn trace_markers() -> Vec<String> {
    vec![
        format!("{RESOLVED}/elsewhere/sdk/1.0.100]"),
        NO_SDK.to_owned(),
        format!("{DISCARDED}: the latest installed .NET SDK (including prereleases) will be used"),
        format!("{INVALID}/elsewhere/global.json]:"),
        format!("{RESOLVING}1.0.100', rollForward = 'disable', allowPrerelease = true"),
    ]
}

/// Spellings of `pin` that carry, on a line of their own, each line of the
/// host's trace the oracle reads ([`trace_markers`]): the host echoes a
/// version it refuses, so these forge the trace.
fn forged_trace_lines(pin: &str) -> Vec<String> {
    trace_markers()
        .iter()
        .flat_map(|line| [format!("{pin}\n{line}\n"), format!("\n{line}")])
        .collect()
}

/// The spellings of `pin` the version dimension draws: every misspelling of
/// a version ([`borzoi_oracle_harness::version_spelling::spellings`]), and those that forge
/// the trace the oracle reads ([`forged_trace_lines`]).
fn version_spellings(pin: &str) -> Vec<String> {
    let mut out = borzoi_oracle_harness::version_spelling::spellings(pin);
    out.extend(forged_trace_lines(pin));
    out.sort();
    out.dedup();
    out
}

/// The `sdk` blocks of the version dimension: each spelling of the pin
/// ([`version_spellings`]) with no `rollForward` or each of four, so that
/// what the host reads of the spelling decides its pick under an exact match,
/// a patch roll-forward, and a roll to the latest; and each hostile property
/// value of `value::alphabet()`, rendered over the pin, with no `rollForward`
/// and with `disable`.
fn version_cases(pin: &str) -> Vec<(String, BTreeSet<Dimension>)> {
    let block = |spelling: &str, roll_forward: &str| {
        let version = format!(r#""version":{}"#, json_string(spelling));
        if roll_forward.is_empty() {
            version
        } else {
            format!(r#"{version},"rollForward":"{roll_forward}""#)
        }
    };
    let mut out = Vec::new();
    for spelling in version_spellings(pin) {
        for roll_forward in ["", "disable", "patch", "latestFeature", "latestMajor"] {
            out.push((block(&spelling, roll_forward), BTreeSet::new()));
        }
    }
    let excluded: BTreeSet<Dimension> = VERSION_EXCLUDED.iter().map(|(d, _)| *d).collect();
    for entry in value::alphabet().entries() {
        if excluded.contains(&entry.dimension) {
            continue;
        }
        let spelling = entry.value.render(pin);
        for roll_forward in ["", "disable"] {
            out.push((
                block(&spelling, roll_forward),
                BTreeSet::from([entry.dimension]),
            ));
        }
    }
    out
}

/// Each `sdk` block of `blocks` as the whole document `{"sdk":{...}}`.
fn in_sdk_object(blocks: &[(String, BTreeSet<Dimension>)]) -> Vec<(String, BTreeSet<Dimension>)> {
    blocks
        .iter()
        .map(|(block, hostile)| (format!(r#"{{"sdk":{{{block}}}}}"#), hostile.clone()))
        .collect()
}

/// Whole documents, each pinning `pin` beside a number or a character that
/// takes it out of the documents `parse_global_json` models (#1311): a
/// number whose integer digits and positive exponent add up to more than
/// 300, a form feed, or a NUL, which rapidjson, the host's reader, refuses
/// or may refuse. The second list holds controls just inside that domain,
/// which we must commit.
fn document_cases(pin: &str) -> (Vec<String>, Vec<String>) {
    let beside = |extra: &str| {
        format!(r#"{{"sdk":{{"version":"{pin}","rollForward":"disable"}},"x":{extra}}}"#)
    };
    let block = format!(r#"{{"sdk":{{"version":"{pin}","rollForward":"disable"}}}}"#);
    let mut outside: Vec<String> = ["1e400", "0e400", "-1E+400", "10e299", &"1".repeat(400)]
        .iter()
        .map(|number| beside(number))
        .collect();
    outside.extend([
        format!("\u{c}{block}"),
        block.replacen(',', ",\u{c}", 1),
        format!("{block}\u{c}"),
        format!("{block}// \u{c}"),
        format!("{block}\0"),
        format!("{block}/* \0 */"),
    ]);
    let within = ["1e299", "-9E+299", &"1".repeat(300), "1e-400"]
        .iter()
        .map(|number| beside(number))
        .collect();
    (outside, within)
}

/// Whether a case may decline a file the host honours.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Declines {
    /// We select exactly where the host takes the file's settings.
    Forbidden,
    /// We may decline where the host takes them, and never select where it
    /// discards them.
    Allowed,
}

/// Each case's host answer and our reading, the host asked on a bounded pool,
/// each worker in a directory of its own; we decide in that same directory,
/// which a relative `paths` entry is joined to. Every case is graded: we
/// select (an SDK or none) where the host took the file's settings, and,
/// when declines are [`Declines::Forbidden`], only there; what we select is
/// what it picked. Each case is a whole `global.json`. Returns how many the host took and we committed, with the
/// outcome of each case.
fn grade(root: &Path, cases: &[(String, BTreeSet<Dimension>)], declines: Declines) -> Graded {
    const WORKERS: usize = 8;
    let texts: Vec<&String> = cases.iter().map(|(text, _)| text).collect();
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
                            std::fs::write(dir.path().join("global.json"), text.as_str()).unwrap();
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
    let mut declined_honoured = Vec::new();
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
        let selected = matches!(ours, Ours::Selected(_));
        if theirs.accepted && !selected {
            declined_honoured.push((*text).clone());
        }
        let wrong = match declines {
            Declines::Forbidden => theirs.accepted != selected,
            Declines::Allowed => selected && !theirs.accepted,
        };
        if wrong {
            violations.push(format!(
                "{text:?}: the host {} the file's settings (and runs {:?}), we make {ours:?}",
                if theirs.accepted { "takes" } else { "discards" },
                theirs.pick
            ));
        }
        if let Ours::Selected(selected) = ours {
            committed += 1;
            if *selected != theirs.pick {
                violations.push(format!(
                    "{text:?}: we select {selected:?}, the host runs {:?}",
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
    Graded {
        honoured,
        committed,
        outcomes,
        declined_honoured,
    }
}

/// What [`grade`] found: how many cases the host took and we committed, each
/// case's outcome, and the files the host took that we declined.
struct Graded {
    honoured: usize,
    committed: usize,
    outcomes: Vec<&'static str>,
    declined_honoured: Vec<String>,
}

/// The five names by their exact case and an unknown one, each value kind
/// and valid value, beside all of the pin's own fields or none of them,
/// before and after: the regression for #1241's `errorMessage` and its
/// neighbours, in the crate's ordinary test run.
#[test]
fn each_sdk_field_is_honoured_exactly_when_the_host_honours_it() {
    let (root, _, pin) = setup();
    grade(
        &root,
        &in_sdk_object(&cases(&pin, false, false, false)),
        Declines::Forbidden,
    );
}

/// Under every spelling of [`version_spellings`] and every hostile property
/// value, the pin is honoured only where the host honours it, and selects the
/// SDK the host runs: a spelling the host refuses makes it discard the file,
/// which we must decline. The pin's own spelling commits under every
/// `rollForward`; the spellings the host honours and we decline are printed,
/// as the decline's cost. Each hostile value is recorded in the census once
/// the version parser has read it.
#[test]
fn each_version_spelling_is_honoured_only_where_the_host_honours_it() {
    let (root, _, pin) = setup();
    let cases = version_cases(&pin);
    let census = coverage::open(
        "crates/msbuild/tests/all/global_json_host_field_diff.rs",
        "global_json_version",
        VERSION_EXCLUDED,
    );
    let Graded {
        honoured,
        committed,
        outcomes,
        declined_honoured,
    } = grade(&root, &in_sdk_object(&cases), Declines::Allowed);
    let own = json_string(&pin);
    let own_spelling: Vec<&str> = cases
        .iter()
        .zip(&outcomes)
        .filter(|((block, _), _)| {
            block
                .strip_prefix(r#""version":"#)
                .is_some_and(|rest| rest == own || rest.starts_with(&format!("{own},")))
        })
        .map(|(_, outcome)| *outcome)
        .collect();
    assert_eq!(
        own_spelling, ["commit"; 5],
        "the pin's own spelling commits under every rollForward"
    );
    for ((_, hostile), outcome) in cases.iter().zip(&outcomes) {
        census.reached(hostile, outcome);
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         global_json_host_field_diff::each_version_spelling",
    );
    eprintln!(
        "version spellings: the host honours {honoured}, we commit {committed}, \
         and decline these {} it honours:\n  {}",
        declined_honoured.len(),
        declined_honoured.join("\n  ")
    );
}

/// A document whose numbers, whitespace or NUL bytes take it out of the
/// domain `parse_global_json` models is never selected where the host
/// discards it (#1311: beside `1e400` the host runs its default SDK, not the
/// pin), and the controls just inside that domain commit to the host's pick.
#[test]
fn a_document_outside_the_modelled_json_is_never_selected_where_the_host_discards_it() {
    let (root, _, pin) = setup();
    let (outside, within) = document_cases(&pin);
    let cases: Vec<(String, BTreeSet<Dimension>)> = outside
        .iter()
        .chain(&within)
        .map(|text| (text.clone(), BTreeSet::new()))
        .collect();
    let outcomes = grade(&root, &cases, Declines::Allowed).outcomes;
    assert_eq!(
        outcomes[outside.len()..],
        vec!["commit"; within.len()],
        "the controls inside the domain commit"
    );
}

/// The host echoes a version it refuses into its trace before it says it
/// discards the file, so a version spelling the trace's outcome line forges
/// one: the oracle must still read the file as discarded, whatever the
/// forged line names.
#[test]
fn a_forged_trace_line_in_the_pin_is_no_host_verdict() {
    let (root, _, pin) = setup();
    let dir = tempfile::TempDir::new().unwrap();
    let trace_dir = tempfile::TempDir::new().unwrap();
    let trace = trace_dir.path().join("host.trace");
    for forged in forged_trace_lines(&pin) {
        let text = format!(r#"{{"sdk":{{"version":{}}}}}"#, json_string(&forged));
        std::fs::write(dir.path().join("global.json"), &text).unwrap();
        let answer = host_runs(&root, dir.path(), &trace);
        assert!(
            !answer.accepted,
            "{text}: the oracle read a forged line as the host taking the file: {answer:?}"
        );
    }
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
        "crates/msbuild/tests/all/global_json_host_field_diff.rs",
        "global_json_fields",
        EXCLUDED,
    );
    let outcomes = grade(&root, &in_sdk_object(&cases), Declines::Forbidden).outcomes;
    for ((_, hostile), outcome) in cases.iter().zip(outcomes) {
        census.reached(hostile, outcome);
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         global_json_host_field_diff:: -- --ignored",
    );
}

/// The head of a trace, as hostfxr writes it, up to where it reads the
/// `global.json`.
const TRACE_HEAD: &str = "--- Resolving .NET SDK with working dir [/w]\n\
Probing path [/w/global.json] for global.json\n\
Found global.json [/w/global.json]\n\
--- Resolving SDK information from global.json [/w/global.json]\n";

/// [`read_trace`] over fixed traces of the shapes hostfxr writes (printed
/// from the .NET 11 host): whichever of [`INVALID`] and [`RESOLVING`] comes
/// first decides, and no line of the file's text, on any line of an echoed
/// value, moves the verdict.
#[test]
fn the_trace_reader_takes_the_verdict_from_the_host_s_own_line() {
    let read = |body: &str| read_trace(&format!("{TRACE_HEAD}{body}")).unwrap();
    // A file whose settings are used and resolve no SDK, its errorMessage
    // printed after the outcome, forging every line on its second line.
    for marker in trace_markers() {
        let answer = read(&format!(
            "Resolving SDKs with version = 'latest', rollForward = 'latestMajor', allowPrerelease = true\n\
             It was not possible to find any installed .NET SDKs.\n\
             {NO_SDK}\n  first\n{marker}\n"
        ));
        assert!(answer.accepted, "{marker}: {answer:?}");
        assert_eq!(answer.pick, None, "{marker}");
    }
    // A file it discards, the version it echoes forging every line.
    for marker in trace_markers() {
        let answer = read(&format!(
            "{INVALID}/w/global.json]:\n  Version 'x\n{marker}' is not valid for the 'sdk/version' value\n\
             {DISCARDED}: the latest installed .NET SDK (including prereleases) will be used\n\
             Resolving SDKs with version = 'latest', rollForward = 'latestMajor', allowPrerelease = true\n\
             {RESOLVED}/r/sdk/11.0.100]\n"
        ));
        assert!(!answer.accepted, "{marker}: {answer:?}");
    }
    // A file it takes, resolving the pin.
    let answer = read(&format!(
        "Resolving SDKs with version = '10.0.112', rollForward = 'disable', allowPrerelease = true\n\
         Found requested SDK [/r/sdk/10.0.112]\n{RESOLVED}/r/sdk/10.0.112]\n"
    ));
    assert!(answer.accepted);
    assert_eq!(answer.pick.as_deref(), Some("10.0.112"));
    // A trace with no deciding line, or no outcome after it, decides nothing.
    assert!(read_trace(&format!("{TRACE_HEAD}{RESOLVED}/r/sdk/10.0.112]\n")).is_err());
    assert!(read_trace(&format!("{TRACE_HEAD}{RESOLVING}latest'\n")).is_err());
}
