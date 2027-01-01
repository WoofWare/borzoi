use std::path::{Path, PathBuf};

use super::{Decline, Event, accept, read_events, read_references};

const ENTRY: &str = "/w/App/App.fsproj";
const OTHER: &str = "/w/Lib/Lib.csproj";

fn file(path: &str) -> Option<PathBuf> {
    Some(PathBuf::from(path))
}

fn started(target: &str, path: &str, context: i64) -> Event {
    Event::TargetStarted {
        target: target.into(),
        file: file(path),
        context,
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

fn changed(item: &str, path: &str, context: i64) -> Event {
    Event::ItemChanged {
        item: item.into(),
        file: file(path),
        context,
    }
}

fn verdict(succeeded: bool, events: &[Event]) -> bool {
    accept(succeeded, events, Path::new(ENTRY)).is_ok()
}

/// The entry's references filled in, in project instance 2, as every SDK
/// does before compiling.
fn filled() -> Event {
    changed("ReferencePathWithRefAssemblies", ENTRY, 2)
}

/// The entry's compile out of date, and nothing else: an answer.
fn compile_out_of_date() -> Vec<Event> {
    vec![
        filled(),
        started("CoreCompile", ENTRY, 2),
        error(Some(ENTRY), 2),
        failed("CoreCompile", ENTRY, 2),
    ]
}

#[test]
fn a_current_build_answers() {
    assert!(verdict(true, &[filled(), started("CoreCompile", ENTRY, 2)]));
}

#[test]
fn a_build_whose_item_changes_went_unseen_declines() {
    assert!(!verdict(true, &[started("CoreCompile", ENTRY, 2)]));
    let elsewhere = [
        changed("ReferencePathWithRefAssemblies", OTHER, 2),
        changed("ReferencePath", ENTRY, 2),
        started("CoreCompile", ENTRY, 2),
    ];
    assert!(!verdict(true, &elsewhere));
}

#[test]
fn the_entry_s_own_compile_out_of_date_answers() {
    assert!(verdict(false, &compile_out_of_date()));
}

#[test]
fn a_build_whose_entry_never_compiles_declines() {
    assert!(!verdict(
        true,
        &[filled(), started("CoreCompile", OTHER, 3)]
    ));
    assert!(!verdict(true, &[filled()]));
}

#[test]
fn a_failed_task_declines_even_in_a_build_that_succeeded() {
    let events = [
        filled(),
        started("CoreCompile", ENTRY, 2),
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
        filled(),
        started("CoreCompile", ENTRY, 2),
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
    let events = [
        filled(),
        started("CoreCompile", ENTRY, 2),
        error(Some(ENTRY), 2),
    ];
    assert!(!verdict(false, &events));
}

#[test]
fn the_references_changing_once_the_compile_has_begun_declines() {
    for item in [
        "ReferencePathWithRefAssemblies",
        "referencepathwithrefassemblies",
    ] {
        let events = [
            filled(),
            started("CoreCompile", ENTRY, 2),
            changed(item, ENTRY, 2),
        ];
        assert!(!verdict(true, &events), "{item}");
        let mut events = compile_out_of_date();
        events.push(changed(item, ENTRY, 2));
        assert!(!verdict(false, &events), "{item}");
    }
}

/// A target that calls the entry again through the `MSBuild` task runs in
/// another context, and changes the same item.
#[test]
fn the_references_changing_in_another_request_on_the_entry_declines() {
    let events = [
        filled(),
        started("CoreCompile", ENTRY, 2),
        changed("ReferencePathWithRefAssemblies", ENTRY, 9),
    ];
    assert!(!verdict(true, &events));
}

#[test]
fn what_the_compile_does_not_read_may_change() {
    let before = [filled(), filled(), started("CoreCompile", ENTRY, 2)];
    assert!(verdict(true, &before));
    let elsewhere = [
        filled(),
        started("CoreCompile", ENTRY, 2),
        changed("ReferencePathWithRefAssemblies", OTHER, 3),
        changed("ReferencePath", ENTRY, 2),
    ];
    assert!(verdict(true, &elsewhere));
    let another_request_before = [
        changed("ReferencePathWithRefAssemblies", ENTRY, 5),
        started("CoreCompile", ENTRY, 2),
    ];
    assert!(verdict(true, &another_request_before));
}

#[test]
fn target_names_compare_as_msbuild_does() {
    assert!(verdict(true, &[filled(), started("corecompile", ENTRY, 2)]));
    let events = [
        changed("referencePathWithRefAssemblies", ENTRY, 2),
        started("CORECOMPILE", ENTRY, 2),
        error(Some(ENTRY), 2),
        failed("coreCompile", ENTRY, 2),
    ];
    assert!(verdict(false, &events));
}

#[test]
fn every_kind_of_event_reads() {
    let text = concat!(
        r#"{"kind":"taskfailed","context":1,"task":"Exec","file":"/w/Lib/Lib.csproj"}"#,
        "\n",
        r#"{"kind":"targetstarted","context":2,"target":"CoreCompile","file":"/w/App/App.fsproj"}"#,
        "\n",
        r#"{"kind":"targetfailed","context":2,"target":"CoreCompile","file":"/w/App/App.fsproj"}"#,
        "\n",
        r#"{"kind":"error","context":-1,"code":null,"file":null,"message":"m"}"#,
        "\n",
        r#"{"kind":"itemchange","context":2,"item":"I","file":"/w/App/App.fsproj","how":"AddItem"}"#,
        "\n",
    );
    let events = read_events(text).unwrap();
    assert_eq!(
        events,
        vec![
            Event::TaskFailed {
                task: "Exec".into(),
                file: file(OTHER)
            },
            started("CoreCompile", ENTRY, 2),
            failed("CoreCompile", ENTRY, 2),
            Event::Error {
                file: None,
                context: -1,
                message: "m".into()
            },
            changed("I", ENTRY, 2),
        ]
    );
}

#[test]
fn an_event_that_does_not_read_declines() {
    for text in [
        "not json",
        r#"{"kind":"targetstarted","context":2,"file":"/w/App/App.fsproj"}"#,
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

/// A result file whose default targets are `defaults`, holding `items`.
fn result(defaults: &str, items: &str) -> String {
    format!(
        r#"{{"Properties":{{"MSBuildProjectDefaultTargets":"{defaults}"}},"Items":{{{items}}}}}"#
    )
}

#[test]
fn references_read_in_order() {
    let items = r#""ReferencePathWithRefAssemblies":[{"Identity":"b","FullPath":"/b.dll"},{"Identity":"a","FullPath":"/a.dll"}]"#;
    assert_eq!(
        read_references(&result("Build", items)).unwrap(),
        vec![PathBuf::from("/b.dll"), PathBuf::from("/a.dll")]
    );
    assert_eq!(
        read_references(&result("Build", "")),
        Err(Decline::NoReferences)
    );
    assert_eq!(
        read_references(&result("Build", r#""ReferencePathWithRefAssemblies":[]"#)),
        Err(Decline::NoReferences)
    );
    assert!(matches!(
        read_references(&result(
            "Build",
            r#""ReferencePathWithRefAssemblies":[{"Identity":"a"}]"#
        )),
        Err(Decline::Unreadable(_))
    ));
}

/// A plain `dotnet build` runs the entry's default targets; the question
/// runs `Build`.
#[test]
fn an_entry_whose_default_targets_are_not_build_declines() {
    let items = r#""ReferencePathWithRefAssemblies":[{"Identity":"a","FullPath":"/a.dll"}]"#;
    assert!(read_references(&result(" build ", items)).is_ok());
    for defaults in ["Trimmed", "Build;Pack", ""] {
        assert!(
            matches!(
                read_references(&result(defaults, items)),
                Err(Decline::NotCurrent(_))
            ),
            "{defaults:?}"
        );
    }
    let missing =
        r#"{"Items":{"ReferencePathWithRefAssemblies":[{"Identity":"a","FullPath":"/a.dll"}]}}"#;
    assert!(read_references(missing).is_err());
}
