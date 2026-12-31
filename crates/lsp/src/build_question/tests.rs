use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{
    Decline, Event, Properties, accept, read_events, read_properties, read_references,
    unchanged_since,
};

const ENTRY: &str = "/w/App/App.fsproj";
const OTHER: &str = "/w/Lib/Lib.csproj";
const SDK: &str = "/dotnet/sdk/10.0.401";
const SDK_TARGETS: &str = "/dotnet/sdk/10.0.401/Microsoft.Common.CurrentVersion.targets";

fn file(path: &str) -> Option<PathBuf> {
    Some(PathBuf::from(path))
}

/// A target of the SDK's, begun in `path`.
fn started(target: &str, path: &str) -> Event {
    started_from(target, path, SDK_TARGETS)
}

/// A target defined in `defined_in`, begun in `path`.
fn started_from(target: &str, path: &str, defined_in: &str) -> Event {
    Event::TargetStarted {
        target: target.into(),
        file: file(path),
        defined_in: file(defined_in),
    }
}

fn failed(target: &str, path: &str, context: i64) -> Event {
    Event::TargetFailed {
        target: target.into(),
        file: file(path),
        context,
    }
}

fn error(path: Option<&str>, context: i64) -> Event {
    Event::Error {
        file: path.map(PathBuf::from),
        context,
        message: "Building target \"CoreCompile\" completely.".into(),
    }
}

fn verdict(succeeded: bool, events: &[Event]) -> bool {
    accept(succeeded, events, Path::new(ENTRY), Path::new(SDK)).is_ok()
}

/// The entry's compile out of date, and nothing else: an answer.
fn compile_out_of_date() -> Vec<Event> {
    vec![
        started("CoreCompile", ENTRY),
        error(Some(ENTRY), 2),
        failed("CoreCompile", ENTRY, 2),
    ]
}

#[test]
fn a_current_build_answers() {
    assert!(verdict(true, &[started("CoreCompile", ENTRY)]));
}

#[test]
fn the_entry_s_own_compile_out_of_date_answers() {
    assert!(verdict(false, &compile_out_of_date()));
}

#[test]
fn a_build_whose_entry_never_compiles_declines() {
    assert!(!verdict(true, &[started("CoreCompile", OTHER)]));
    assert!(!verdict(true, &[]));
}

#[test]
fn a_failed_task_declines_even_in_a_build_that_succeeded() {
    let events = [
        started("CoreCompile", ENTRY),
        Event::TaskFailed {
            task: "Exec".into(),
            file: file(OTHER),
        },
    ];
    assert!(!verdict(true, &events));
}

#[test]
fn another_project_s_compile_out_of_date_declines() {
    let mut events = compile_out_of_date();
    events.push(failed("CoreCompile", OTHER, 3));
    assert!(!verdict(false, &events));
}

#[test]
fn another_target_of_the_entry_out_of_date_declines() {
    let events = [
        started("CoreCompile", ENTRY),
        error(Some(ENTRY), 2),
        failed("GenerateBuildDependencyFile", ENTRY, 2),
    ];
    assert!(!verdict(false, &events));
}

#[test]
fn an_error_outside_the_failed_compile_declines() {
    for stray in [error(Some(OTHER), 3), error(Some(ENTRY), 9), error(None, 2)] {
        let mut events = compile_out_of_date();
        events.push(stray.clone());
        assert!(!verdict(false, &events), "{stray:?}");
    }
}

#[test]
fn a_failed_build_with_no_failed_target_declines() {
    let events = [started("CoreCompile", ENTRY), error(Some(ENTRY), 2)];
    assert!(!verdict(false, &events));
}

/// Once the entry's compile has begun, a target of the project's own or of a
/// package's declines, or one with no file, in any request on the entry; one
/// that isn't in the entry, or came before the compile, doesn't.
#[test]
fn a_target_not_the_sdk_s_after_the_compile_declines() {
    for defined_in in [
        "/w/App/App.fsproj",
        "/nuget/some.package/build/some.targets",
        "/dotnet/sdk/10.0.4010/x.targets",
    ] {
        let events = [
            started("CoreCompile", ENTRY),
            started_from("Late", ENTRY, defined_in),
        ];
        assert!(!verdict(true, &events), "{defined_in}");
    }
    let no_file = [
        started("CoreCompile", ENTRY),
        Event::TargetStarted {
            target: "Late".into(),
            file: file(ENTRY),
            defined_in: None,
        },
    ];
    assert!(!verdict(true, &no_file));
    let fine = [
        started_from("Before", ENTRY, "/nuget/nerdbank/build/nbgv.targets"),
        started("CoreCompile", ENTRY),
        started_from("Elsewhere", OTHER, "/w/Lib/Lib.csproj"),
        started("GenerateBuildDependencyFile", ENTRY),
    ];
    assert!(verdict(true, &fine));
}

#[test]
fn target_names_compare_as_msbuild_does() {
    assert!(verdict(true, &[started("corecompile", ENTRY)]));
    let events = [
        started("CORECOMPILE", ENTRY),
        error(Some(ENTRY), 2),
        failed("coreCompile", ENTRY, 2),
    ];
    assert!(verdict(false, &events));
}

#[test]
fn every_kind_of_event_reads() {
    let text = concat!(
        r#"{"kind":"project","context":1,"file":"/w/Lib/Lib.csproj"}"#,
        "\n",
        r#"{"kind":"taskfailed","context":1,"task":"Exec","file":"/w/Lib/Lib.csproj"}"#,
        "\n",
        r#"{"kind":"targetstarted","context":2,"target":"CoreCompile","file":"/w/App/App.fsproj","definedin":"/dotnet/sdk/10.0.401/Microsoft.Common.CurrentVersion.targets"}"#,
        "\n",
        r#"{"kind":"targetfailed","context":2,"target":"CoreCompile","file":"/w/App/App.fsproj"}"#,
        "\n",
        r#"{"kind":"error","context":-1,"code":null,"file":null,"message":"m"}"#,
        "\n",
    );
    let events = read_events(text).unwrap();
    assert_eq!(
        events,
        vec![
            Event::Project {
                file: PathBuf::from(OTHER)
            },
            Event::TaskFailed {
                task: "Exec".into(),
                file: file(OTHER)
            },
            started("CoreCompile", ENTRY),
            failed("CoreCompile", ENTRY, 2),
            Event::Error {
                file: None,
                context: -1,
                message: "m".into()
            },
        ]
    );
}

#[test]
fn an_event_that_does_not_read_declines() {
    for text in [
        "not json",
        r#"{"kind":"targetstarted","context":2,"file":"/w/App/App.fsproj"}"#,
        r#"{"kind":"project","context":2}"#,
        r#"{"kind":"newkind","context":2}"#,
        r#"{"context":2}"#,
        r#"{"kind":"error","message":"no context"}"#,
    ] {
        assert!(
            matches!(read_events(text), Err(Decline::Unreadable(_))),
            "{text}"
        );
    }
}

/// A result file with these properties, holding `items`.
fn result(defaults: &str, cross: &str, items: &str) -> String {
    format!(
        r#"{{"Properties":{{"MSBuildProjectDefaultTargets":"{defaults}","IsCrossTargetingBuild":"{cross}","MSBuildBinPath":"{SDK}"}},"Items":{{{items}}}}}"#
    )
}

#[test]
fn references_read_in_order() {
    let items = r#""ReferencePathWithRefAssemblies":[{"Identity":"b","FullPath":"/b.dll"},{"Identity":"a","FullPath":"/a.dll"}]"#;
    assert_eq!(
        read_references(&result("Build", "", items)).unwrap(),
        vec![PathBuf::from("/b.dll"), PathBuf::from("/a.dll")]
    );
    assert_eq!(
        read_references(&result("Build", "", "")),
        Err(Decline::NoReferences)
    );
    assert_eq!(
        read_references(&result(
            "Build",
            "",
            r#""ReferencePathWithRefAssemblies":[]"#
        )),
        Err(Decline::NoReferences)
    );
    assert!(matches!(
        read_references(&result(
            "Build",
            "",
            r#""ReferencePathWithRefAssemblies":[{"Identity":"a"}]"#
        )),
        Err(Decline::Unreadable(_))
    ));
}

/// A plain `dotnet build` runs the entry's default targets; the question
/// runs `Build`. And a build of several frameworks compiles nothing itself.
#[test]
fn properties_read_and_decline() {
    assert_eq!(
        read_properties(&result(" build ", "", "")),
        Ok(Properties {
            sdk: PathBuf::from(SDK)
        })
    );
    for defaults in ["Trimmed", "Build;Pack", ""] {
        assert!(
            matches!(
                read_properties(&result(defaults, "", "")),
                Err(Decline::NotCurrent(_))
            ),
            "{defaults:?}"
        );
    }
    for cross in ["true", " True "] {
        assert!(
            matches!(
                read_properties(&result("Build", cross, "")),
                Err(Decline::NotCurrent(_))
            ),
            "{cross:?}"
        );
    }
    assert!(read_properties(r#"{"Properties":{"MSBuildProjectDefaultTargets":"Build"}}"#).is_err());
}

/// A file made in a project's directory while the question ran declines;
/// one in the project's own `bin` or `obj`, or in the SDK's projects,
/// doesn't; one in a deeper `obj` does.
#[test]
#[allow(clippy::disallowed_methods, reason = "a fixture of the test's own")]
fn a_file_made_during_the_question_declines() {
    let dir = tempfile::tempdir().unwrap();
    let lib = dir.path().join("Lib");
    let project = lib.join("Lib.csproj");
    let write = |rel: &str| {
        let path = lib.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
    };
    write("Lib.csproj");
    write("A.cs");
    let sdk = Path::new(SDK);
    let projects = std::slice::from_ref(&project);
    // From now on: what was written before predates it.
    let since = SystemTime::now();
    assert!(unchanged_since(projects, sdk, since).is_ok());
    // A moment before the fixture was written, it all counts as made since.
    let before = since - Duration::from_secs(60);
    assert!(unchanged_since(projects, sdk, before).is_err());
    write("obj/Debug/Gen.cs");
    write("bin/Debug/Lib.dll");
    // Only `bin` and `obj` were written, which are skipped, directory and all.
    assert!(
        unchanged_since(projects, sdk, since).is_ok(),
        "{:?}",
        unchanged_since(projects, sdk, since)
    );
    write("sub/obj/Deep.cs");
    assert!(
        unchanged_since(projects, sdk, since).is_err(),
        "a deeper obj is the project's own"
    );
    let sdk_project = PathBuf::from(SDK).join("NuGet.targets");
    assert!(unchanged_since(&[sdk_project], sdk, since).is_ok());
}
