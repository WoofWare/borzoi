//! The project-check oracles ([`ORACLES`]) describe
//! the code fsc compiles, as it is when they are asked, or refuse.
//!
//! Each takes its records from FCS's whole-project check. These could still
//! put something other than the build's code in a record, and each case here
//! puts one to each oracle:
//!
//! - a `#line` directive, which moves where FCS reports a range (so a record
//!   keyed by the reported file would hold another file's diagnostics) and
//!   what `__SOURCE_FILE__` is. The oracles refuse a source that may hold one.
//! - a resident oracle asked about a file rewritten without its modification
//!   time moving, which FCS would answer from the text it checked before;
//! - a `#r` in a source. Under `#if EDITING` it is no reference of the build's,
//!   and an active one is a reference FCS's project check does not read, so
//!   the oracles refuse a source whose build branches hold one;
//! - a reference that is not a file or not an assembly, which fsc rejects and
//!   FCS's project check does not report, so the oracles refuse it.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use serde_json::Value;

use crate::common::{
    ensure_fsharp_compiler_service_dll, fcs_dump_batch_child, host_fs, request_for,
};

const ORACLES: [&str; 3] = ["uses-project-batch", "name-tables-batch", "xmldoc-batch"];

/// The resident child of `oracle`, one per oracle for the whole group, held
/// for a test's whole sequence of requests.
fn resident(oracle: &'static str) -> MutexGuard<'static, borzoi_oracle_harness::BatchChild> {
    static CHILDREN: [OnceLock<Mutex<borzoi_oracle_harness::BatchChild>>; 3] =
        [const { OnceLock::new() }; 3];
    let i = ORACLES
        .iter()
        .position(|o| *o == oracle)
        .expect("a project-check oracle");
    CHILDREN[i]
        .get_or_init(|| Mutex::new(fcs_dump_batch_child(oracle)))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn write(path: &Path, text: &str) {
    std::fs::write(path, text).expect("write fixture");
}

/// `oracle`'s answer for the project of `paths`: the payload, or the
/// refusal's message.
fn ask(
    child: &mut borzoi_oracle_harness::BatchChild,
    oracle: &str,
    paths: &[&Path],
) -> Result<Value, String> {
    ask_with_refs(child, oracle, paths, &[])
}

/// [`ask`], with `refs` referenced beside the SDK's own: a fixture request.
fn ask_with_refs(
    child: &mut borzoi_oracle_harness::BatchChild,
    oracle: &str,
    paths: &[&Path],
    refs: &[&Path],
) -> Result<Value, String> {
    ask_with(child, oracle, paths, refs, false)
}

/// [`ask_with_refs`] for a real project's inputs, which may change during a
/// run (`inputsMayChange`, the oracle's module doc): a request only a fresh
/// child serves.
fn ask_real(
    child: &mut borzoi_oracle_harness::BatchChild,
    oracle: &str,
    paths: &[&Path],
    refs: &[&Path],
) -> Result<Value, String> {
    ask_with(child, oracle, paths, refs, true)
}

fn ask_with(
    child: &mut borzoi_oracle_harness::BatchChild,
    oracle: &str,
    paths: &[&Path],
    refs: &[&Path],
    inputs_may_change: bool,
) -> Result<Value, String> {
    let request = serde_json::json!({
        "paths": paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "refs": refs.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "inputsMayChange": inputs_may_change,
    });
    let line = child.request(&request_for(oracle, request).to_string());
    let v: Value = serde_json::from_str(&line)
        .unwrap_or_else(|e| panic!("{oracle}: unparseable response ({e}): {line}"));
    match v.get("BatchError") {
        Some(err) => Err(err.as_str().unwrap_or_default().to_string()),
        None => Ok(v),
    }
}

/// `oracle`'s answer for the project of `paths`, a refusal panicking.
fn check(child: &mut borzoi_oracle_harness::BatchChild, oracle: &str, paths: &[&Path]) -> Value {
    ask(child, oracle, paths).unwrap_or_else(|err| panic!("{oracle} refused the request: {err}"))
}

/// The record of the file named `name`.
fn record<'a>(answer: &'a Value, name: &str) -> &'a Value {
    answer["Files"]
        .as_array()
        .expect("Files")
        .iter()
        .find(|f| {
            Path::new(f["Path"].as_str().expect("Path"))
                .file_name()
                .is_some_and(|n| n == name)
        })
        .unwrap_or_else(|| panic!("no record for {name}: {answer}"))
}

fn error_numbers(file: &Value) -> Vec<i64> {
    file["Diagnostics"]
        .as_array()
        .expect("Diagnostics")
        .iter()
        .filter(|d| d["Severity"] == "Error")
        .map(|d| d["ErrorNumber"].as_i64().expect("ErrorNumber"))
        .collect()
}

/// The names of the uses in a record, under either oracle's spelling.
fn use_names(file: &Value) -> Vec<String> {
    file["Uses"]
        .as_array()
        .expect("Uses")
        .iter()
        .map(|u| {
            u.get("SymbolName")
                .or_else(|| u.get("Name"))
                .and_then(Value::as_str)
                .expect("a use's name")
                .to_string()
        })
        .collect()
}

/// A source that may hold a line directive is refused: one naming another
/// source would put this file's error in that file's record, and one naming
/// a file of a name `__SOURCE_FILE__` reads changes what the code means.
#[test]
fn a_line_directive_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let a = dir.path().join("A.fs");
    let b = dir.path().join("B.fs");
    write(
        &a,
        &format!(
            "module A\n#line 1 \"{}\"\nlet movedBinding : int = \"\"\n",
            b.display()
        ),
    );
    write(&b, "module B\nlet y = 1\n");
    for oracle in ORACLES {
        let mut child = resident(oracle);
        match ask(&mut child, oracle, &[&a, &b]) {
            Err(why) if why.contains("line directive") => {}
            other => panic!("{oracle}: a line directive must be refused: {other:?}"),
        }
    }
}

/// FCS honours a line directive after other text on its line, so that is
/// refused too.
#[test]
fn a_line_directive_after_other_text_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let a = dir.path().join("A.fs");
    let b = dir.path().join("B.fs");
    write(
        &a,
        &format!(
            "module A\n(* comment *) #line 1 \"{}\"\nlet moved : int = \"\"\n",
            b.display()
        ),
    );
    write(&b, "module B\nlet y = 1\n");
    for oracle in ORACLES {
        let mut child = resident(oracle);
        match ask(&mut child, oracle, &[&a, &b]) {
            Err(why) if why.contains("line directive") => {}
            other => panic!("{oracle}: a line directive must be refused: {other:?}"),
        }
    }
}

/// A reference fsc would reject (FS0084: not a file, or not an assembly) is
/// refused. FCS's project check resolves its references without reporting
/// these, so without the refusal a project with one would look clean.
#[test]
fn an_unreadable_reference_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let a = dir.path().join("A.fs");
    write(&a, "module A\nlet x = 1\n");
    let missing = dir.path().join("Missing.dll");
    let not_an_assembly = dir.path().join("NotAnAssembly.dll");
    write(&not_an_assembly, "not an assembly");
    for oracle in ORACLES {
        let mut child = resident(oracle);
        for reference in [&missing, &not_an_assembly] {
            match ask_with_refs(&mut child, oracle, &[&a], &[reference]) {
                Err(why) if why.contains("reference") => {}
                other => panic!("{oracle}: {reference:?} must be refused: {other:?}"),
            }
        }
    }
}

/// A child serves a request whose inputs may change only as its first, and
/// nothing after one: a later request of either kind is refused, and so is
/// such a request after a fixture request. So an answer to such a request is
/// the one a fresh process gives, whatever FCS and the CLR keep across
/// requests (the oracle's module doc); the harnesses put each one to a fresh
/// child.
#[test]
fn a_request_whose_inputs_may_change_is_a_fresh_childs_only_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let a = dir.path().join("A.fs");
    write(&a, "module A\nlet y = 1\n");
    for oracle in ORACLES {
        let mut child = fcs_dump_batch_child(oracle);
        ask_real(&mut child, oracle, &[&a], &[])
            .unwrap_or_else(|err| panic!("{oracle}: a fresh child's first request: {err}"));
        match ask_real(&mut child, oracle, &[&a], &[]) {
            Err(why) if why.contains("start a fresh child") => {}
            other => panic!("{oracle}: a second request must be refused: {other:?}"),
        }
        match ask(&mut child, oracle, &[&a]) {
            Err(why) if why.contains("start a fresh child") => {}
            other => panic!("{oracle}: a fixture request after one must be refused: {other:?}"),
        }

        child.finish(Duration::from_secs(30));

        let mut child = fcs_dump_batch_child(oracle);
        check(&mut child, oracle, &[&a]);
        match ask_real(&mut child, oracle, &[&a], &[]) {
            Err(why) if why.contains("start a fresh child") => {}
            other => panic!("{oracle}: one after a fixture request must be refused: {other:?}"),
        }
        check(&mut child, oracle, &[&a]);
        child.finish(Duration::from_secs(30));
    }
}

/// A request the oracle cannot read exactly is refused: a field it does not
/// know (a misspelt `inputsMayChange`) or given twice, a mode flag that is
/// not `true` or `false`, and a list holding something other than strings.
/// So no caller's mistake selects a mode or a reference set it did not ask
/// for, and a refused request leaves the child fresh.
#[test]
fn a_request_the_oracle_cannot_read_exactly_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let a = dir.path().join("A.fs");
    write(&a, "module A\nlet y = 1\n");
    let paths = serde_json::json!([a.display().to_string()]);
    // Each request's text, and what its refusal must name.
    let cases: Vec<(String, &str)> = [
        (r#""inputMayChange":true"#, "unknown field inputMayChange"),
        (
            r#""inputsMayChange":true,"inputsMayChange":false"#,
            "field inputsMayChange given twice",
        ),
        (
            r#""inputsMayChange":"true""#,
            "inputsMayChange must be true or false",
        ),
        (
            r#""inputsMayChange":1"#,
            "inputsMayChange must be true or false",
        ),
        (
            r#""inputsMayChange":null"#,
            "inputsMayChange must be true or false",
        ),
        (
            r#""exclusiveRefs":"true""#,
            "exclusiveRefs must be true or false",
        ),
        (r#""refs":"Lib.dll""#, "refs: expected an array"),
        (r#""refs":[1]"#, "refs: expected a string"),
        (r#""defines":[null]"#, "defines: expected a string"),
        (r#""langversion":8"#, "langversion: expected a string"),
    ]
    .into_iter()
    .map(|(field, why)| (format!(r#"{{"paths":{paths},{field}}}"#), why))
    .collect();
    for oracle in ORACLES {
        let mut child = fcs_dump_batch_child(oracle);
        for (request, why) in &cases {
            let line = child.request(request);
            let v: Value = serde_json::from_str(&line).expect("a JSON response");
            match v.get("BatchError").and_then(Value::as_str) {
                Some(err) if err.contains(why) => {}
                _ => panic!("{oracle}: {request} must be refused ({why}): {line}"),
            }
        }
        ask_real(&mut child, oracle, &[&a], &[])
            .unwrap_or_else(|err| panic!("{oracle}: the child is still fresh: {err}"));
        child.finish(Duration::from_secs(30));
    }
}

/// Every hostile spelling of a well-formed request (`hostile::wire`) is
/// refused or means that request: the driver refuses what is not one line,
/// and the oracle answers anything else with a refusal or with exactly the
/// well-formed request's answer. So no spelling of a request is read as
/// another request: a misspelt, repeated, mistyped or dropped field never
/// selects a mode or a reference set the caller did not write.
#[test]
fn every_hostile_spelling_of_a_request_is_refused_or_means_it() {
    use std::collections::BTreeSet;

    use borzoi_oracle_harness::BatchFailure;
    use borzoi_oracle_harness::hostile::{coverage, wire};

    let dir = tempfile::tempdir().expect("temp dir");
    let a = dir.path().join("A.fs");
    write(&a, "module A\nlet y = 1\n");
    // Every field a project-check request has, each at its default but
    // `paths`, so that dropping one leaves the request it was. FCS names an
    // assembly after its last source file unless it's told the name.
    let request = serde_json::json!({
        "paths": [a.display().to_string()],
        "refs": [],
        "defines": [],
        "langversion": null,
        "assemblyName": "A",
        "exclusiveRefs": false,
        "inputsMayChange": false,
    });
    let census = coverage::open(file!(), "project_check_requests", &[]);
    for oracle in ORACLES {
        let request = request_for(oracle, request.clone());
        let mutations = wire::mutations(&request);
        let mut child = fcs_dump_batch_child(oracle);
        let expected = child.request(&request.to_string());
        assert!(
            !expected.contains("\"BatchError\""),
            "{oracle}: the well-formed request is answered: {expected}"
        );
        census.reached(&BTreeSet::new(), "answer");
        for entry in mutations.entries() {
            let hostile = BTreeSet::from([entry.dimension]);
            // A request goes over the pipe as text: bytes that are not UTF-8
            // are no request the driver can be handed.
            let Ok(text) = std::str::from_utf8(&entry.value) else {
                continue;
            };
            let outcome = match child.try_request(text) {
                Err(BatchFailure::NotOneLine) => "driver-refuse",
                Err(other) => panic!("{oracle}: {} ({text:?}): {other}", entry.why),
                Ok(line) => {
                    let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| {
                        panic!(
                            "{oracle}: {} ({text:?}): unparseable ({e}): {line}",
                            entry.why
                        )
                    });
                    if v.get("BatchError").is_some() {
                        "refuse"
                    } else {
                        assert_eq!(
                            line, expected,
                            "{oracle}: {} ({text:?}) is answered as another request",
                            entry.why
                        );
                        "same-answer"
                    }
                }
            };
            census.reached(&hostile, outcome);
        }
        child.finish(Duration::from_secs(30));
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all \
         project_check_records::every_hostile_spelling_of_a_request_is_refused_or_means_it",
    );
}

/// Every assembly name, hostile ones included (`hostile::value` and
/// `hostile::name`), is refused, or is the name FCS checks the project under:
/// every use of the project's own symbols reports it as their assembly. Both
/// oracles refuse the same names. A library's `InternalsVisibleTo` is matched
/// against this name, so a name FCS read otherwise would check the project as
/// some other library's friend, or as nobody's.
#[test]
fn an_assembly_name_is_refused_or_is_the_one_fcs_checks_under() {
    use std::collections::BTreeSet;

    use borzoi_oracle_harness::hostile::{Dimension, coverage, name, value};

    let dir = tempfile::tempdir().expect("temp dir");
    let a = dir.path().join("A.fs");
    write(&a, "module A\nlet y = 1\nlet z = y\n");
    let census = coverage::open(
        file!(),
        "project_check_assembly_names",
        &[(
            Dimension::NonUtf8,
            "a request is JSON text, which holds no bytes that aren't UTF-8",
        )],
    );
    let plain = "App";
    let mut names: Vec<(BTreeSet<Dimension>, String)> = vec![(BTreeSet::new(), plain.to_owned())];
    names.extend(
        value::alphabet()
            .entries()
            .iter()
            .map(|e| (BTreeSet::from([e.dimension]), e.value.render(plain))),
    );
    names.extend(
        name::as_text(plain, "")
            .into_iter()
            .map(|e| (BTreeSet::from([e.dimension]), e.value)),
    );
    let mut uses = resident("uses-project-batch");
    let mut xmldoc = resident("xmldoc-batch");
    for (hostile, assembly) in &names {
        let request = serde_json::json!({
            "paths": [a.display().to_string()],
            "assemblyName": assembly,
        })
        .to_string();
        let answer = |child: &mut borzoi_oracle_harness::BatchChild| -> Value {
            serde_json::from_str(&child.request(&request)).expect("a JSON response")
        };
        let checked = answer(&mut uses);
        let refused = checked.get("BatchError").is_some();
        assert_eq!(
            answer(&mut xmldoc).get("BatchError").is_some(),
            refused,
            "the two oracles take the same names: {assembly:?}"
        );
        let outcome = if refused {
            "refuse"
        } else {
            let own: Vec<&Value> = record(&checked, "A.fs")["Uses"]
                .as_array()
                .expect("Uses")
                .iter()
                .filter(|u| u["FullName"].as_str().is_some_and(|n| n.starts_with("A.")))
                .map(|u| &u["Assembly"])
                .collect();
            assert!(!own.is_empty(), "A.fs uses its own symbols: {checked}");
            assert!(
                own.iter().all(|n| n.as_str() == Some(assembly.as_str())),
                "FCS checks the project as {assembly:?}: {own:?}"
            );
            "named"
        };
        census.reached(hostile, outcome);
    }
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all \
         project_check_records::an_assembly_name_is_refused_or_is_the_one_fcs_checks_under",
    );
}

/// The name each oracle is given is the one FCS checks the project under:
/// a library that lets `App` see its internals lets a project checked as
/// `App` use them, and not one checked under FCS's default name (its last
/// source file's, `A`). So a project-check oracle that ignored the name would
/// answer the second request as the first.
#[test]
fn a_friend_library_s_internals_are_seen_under_the_name_given() {
    use borzoi_oracle_harness::project_graph::{
        GraphProject, LangVersion, PlainName, Reference, Target, compile_request_line,
        framework_references,
    };

    let dir = tempfile::tempdir().expect("temp dir");
    let root = host_fs::canonicalize(dir.path()).expect("canonical temp dir");
    let lib_source = root.join("Lib.fs");
    write(
        &lib_source,
        "namespace L\nmodule internal Hidden =\n    let secret = 1\n\
         [<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"App\")>]\ndo ()\n",
    );
    let out = root.join("out");
    std::fs::create_dir_all(&out).expect("mkdir out");
    let library = GraphProject {
        id: PlainName::new("lib").expect("a plain name"),
        assembly_name: PlainName::new("Lib").expect("a plain name"),
        target: Target::Library,
        lang_version: LangVersion::new(9, 0),
        sources: vec![lib_source],
        defines: Vec::new(),
        references: framework_references()
            .iter()
            .map(|dll| Reference::Dll(dll.clone()))
            .collect(),
    };
    let request = compile_request_line(&library, &out).expect("a valid compile request");
    let mut compiler = fcs_dump_batch_child("uses-project-graph-batch");
    let compiled: Value =
        serde_json::from_str(&compiler.request(request.as_line())).expect("a JSON response");
    compiler.finish(Duration::from_secs(30));
    let lib = PathBuf::from(
        compiled["Output"]
            .as_str()
            .unwrap_or_else(|| panic!("the library compiles: {compiled}")),
    );
    let a = root.join("A.fs");
    write(&a, "module A\nlet y = L.Hidden.secret\n");
    for oracle in ORACLES {
        let mut child = resident(oracle);
        let errors_as = |child: &mut borzoi_oracle_harness::BatchChild, name: Option<&str>| {
            let mut request = serde_json::json!({
                "paths": [a.display().to_string()],
                "refs": [lib.display().to_string()],
            });
            if let Some(name) = name {
                request["assemblyName"] = serde_json::json!(name);
            }
            let answer: Value =
                serde_json::from_str(&child.request(&request_for(oracle, request).to_string()))
                    .expect("a JSON response");
            assert!(answer.get("BatchError").is_none(), "{oracle}: {answer}");
            error_numbers(record(&answer, "A.fs"))
        };
        assert_eq!(
            errors_as(&mut child, Some("App")),
            Vec::<i64>::new(),
            "{oracle}: a friend sees the internal module"
        );
        assert_ne!(
            errors_as(&mut child, None),
            Vec::<i64>::new(),
            "{oracle}: under its default name, `A` is no friend"
        );
    }
}

/// A fixture reference rewritten in place breaks the precondition the
/// fixture requests rest on (the oracle's module doc), so the next request
/// naming it is refused, naming the path, rather than answered from what FCS
/// kept of the old bytes. However the request spells the path.
#[test]
fn a_fixture_reference_rewritten_in_place_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let a = dir.path().join("A.fs");
    write(&a, "module A\nlet z = FSharp.Compiler.Text.Range.Zero\n");
    let fcs = ensure_fsharp_compiler_service_dll();
    let other = fcs
        .parent()
        .expect("the oracle's directory")
        .join("FSharp.Core.dll");
    let lib = dir.path().join("Lib.dll");
    let lib_respelled = dir.path().join(".").join("Lib.dll");
    for oracle in ORACLES {
        let mut child = resident(oracle);
        std::fs::copy(&fcs, &lib).expect("copy the referenced assembly");
        let first = ask_with_refs(&mut child, oracle, &[&a], &[&lib])
            .unwrap_or_else(|err| panic!("{oracle} refused: {err}"));
        assert_eq!(
            error_numbers(record(&first, "A.fs")),
            Vec::<i64>::new(),
            "{oracle}: the type resolves in the reference: {first}"
        );
        std::fs::copy(&other, &lib).expect("rewrite the referenced assembly");
        match ask_with_refs(&mut child, oracle, &[&a], &[&lib_respelled]) {
            Err(why)
                if why.contains("reused a path") && why.contains(&lib.display().to_string()) => {}
            other => panic!("{oracle}: a fixture reused a path, which must be refused: {other:?}"),
        }
    }
}

/// Two sources FCS takes for one file (names equal under its culture-aware,
/// case-blind comparison) are refused: one file's record would hold the
/// other's uses, and the other's none.
#[test]
fn sources_fcs_takes_for_one_file_are_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let a = dir.path().join("Slot.fs");
    let b = dir.path().join("Sl\u{ad}ot.fs");
    let c = dir.path().join("Use.fs");
    write(&a, "module Slot\nlet a = 1\n");
    write(&b, "module Slot2\nlet b = 2\n");
    write(&c, "module Use\nlet c = Slot.a + Slot2.b\n");
    for oracle in ORACLES {
        let mut child = resident(oracle);
        match ask(&mut child, oracle, &[&a, &b, &c]) {
            Err(why) if why.contains("one file") => {}
            other => panic!("{oracle}: conflated sources must be refused: {other:?}"),
        }
    }
}

/// A line directive after an operator spelled with `//` is a directive, not
/// a comment, and is refused: no reading of the line short of FCS's lexer
/// tells the two apart, so any directive-shaped text refuses.
#[test]
fn a_line_directive_after_a_slash_operator_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let a = dir.path().join("A.fs");
    let b = dir.path().join("B.fs");
    write(
        &a,
        &format!(
            "module A\nlet (+//) x y = x + y\nlet t = 1 +// 2 #line 100 \"{}\"\nlet moved : int = \"\"\n",
            b.display()
        ),
    );
    write(&b, "module B\nlet y = 1\n");
    for oracle in ORACLES {
        let mut child = resident(oracle);
        match ask(&mut child, oracle, &[&a, &b]) {
            Err(why) if why.contains("line directive") => {}
            other => panic!("{oracle}: a line directive must be refused: {other:?}"),
        }
    }
}

/// A resident oracle reads the sources as they are now: a file rewritten
/// with its modification time put back is answered from its new text.
#[test]
fn a_rewrite_that_keeps_the_modification_time_is_read() {
    let dir = tempfile::tempdir().expect("temp dir");
    let a = dir.path().join("A.fs");
    for oracle in ORACLES {
        let mut child = resident(oracle);
        write(&a, "module A\nlet before = 1\n");
        let stamp = host_fs::metadata(&a)
            .and_then(|m| m.modified())
            .expect("modification time");
        let first = check(&mut child, oracle, &[&a]);
        assert!(
            use_names(record(&first, "A.fs")).contains(&"before".to_string()),
            "{oracle}: {first}"
        );
        write(&a, "module A\nlet afterw = 1\n");
        host_fs::set_modified(&a, stamp).expect("restore the modification time");
        let second = check(&mut child, oracle, &[&a]);
        let names = use_names(record(&second, "A.fs"));
        assert!(
            names.contains(&"afterw".to_string()) && !names.contains(&"before".to_string()),
            "{oracle}: the second answer reads the new text: {second}"
        );
    }
}

/// An active `#r` in a source names an assembly the build references and the
/// project check does not read, so the request is refused.
#[test]
fn an_active_source_reference_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let dll = ensure_fsharp_compiler_service_dll();
    let script: PathBuf = dir.path().join("A.fsx");
    write(
        &script,
        &format!(
            "#r \"{}\"\nlet z = FSharp.Compiler.Text.Range.Zero\n",
            dll.display()
        ),
    );
    for oracle in ORACLES {
        let mut child = resident(oracle);
        match ask(&mut child, oracle, &[&script]) {
            Err(why) if why.contains("#r") => {}
            other => panic!("{oracle}: an active #r must be refused: {other:?}"),
        }
    }
}

/// fsc ignores a `#r` in a nested module (FS0236, a warning), so it names
/// nothing the build reads and the project is checked.
#[test]
fn a_reference_in_a_nested_module_is_checked() {
    let dir = tempfile::tempdir().expect("temp dir");
    let script: PathBuf = dir.path().join("A.fsx");
    write(
        &script,
        "module Inner =\n    #r \"Missing.dll\"\n    let x = 1\n",
    );
    for oracle in ORACLES {
        let mut child = resident(oracle);
        let answer = check(&mut child, oracle, &[&script]);
        assert_eq!(
            error_numbers(record(&answer, "A.fsx")),
            Vec::<i64>::new(),
            "{oracle}: {answer}"
        );
        assert_eq!(
            error_numbers(&answer),
            Vec::<i64>::new(),
            "{oracle}: no error in no file either: {answer}"
        );
    }
}

/// A `#r` under `#if EDITING` is not a reference of the build's: the type it
/// would supply is unbound, as fsc reports (FS0039).
#[test]
fn a_reference_under_editing_is_not_read() {
    let dir = tempfile::tempdir().expect("temp dir");
    let dll = ensure_fsharp_compiler_service_dll();
    let script: PathBuf = dir.path().join("A.fsx");
    write(
        &script,
        &format!(
            "#if EDITING\n#r \"{}\"\n#endif\nlet z = FSharp.Compiler.Text.Range.Zero\n",
            dll.display()
        ),
    );
    for oracle in ORACLES {
        let mut child = resident(oracle);
        let answer = check(&mut child, oracle, &[&script]);
        assert!(
            error_numbers(record(&answer, "A.fsx")).contains(&39),
            "{oracle}: the build does not reference the assembly, so the type is unbound: {answer}"
        );
    }
}
