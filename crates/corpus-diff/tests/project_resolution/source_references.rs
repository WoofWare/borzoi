//! Does FCS give the same answers when we reference a library's source
//! and when we reference its compiled DLL?
//!
//! Check the consumer twice and compare every symbol use and diagnostic.
//! For example, if the consumer refers to an internal value that it can't
//! access, FCS should report the same error both times.
//!
//! This is the D1(G, C) check in the crate's `AGENTS.md`. G is a generated
//! project graph and C is the consumer's whole-project result. The check
//! assumes FCS interprets the same arguments consistently when checking
//! and compiling the library. It makes no claim about the arguments a
//! real build would pass.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use borzoi_corpus_diff::{FcsInvokeError, ProjectGraphOracle};
use borzoi_oracle_harness::project_graph::{
    FixtureFile, FixtureProject, GraphResponse, PlainName, ProjectGraphFixture, Target,
    framework_references,
};
use serde_json::Value;

use super::source_reference_gen::{
    ANCHOR_USE, Case, DEFINED_USE, LIBRARY_DEFINE, anchor_module, consumer_files, generate, kinds,
    library_files, middle_files,
};

fn name(s: &str) -> PlainName {
    PlainName::new(s).expect("a plain name")
}

fn project(n: &str, sources: Vec<(String, String)>, refs: &[&str]) -> FixtureProject {
    FixtureProject {
        project_refs: refs.iter().map(|r| name(r)).collect(),
        ..FixtureProject::new(
            name(n),
            sources
                .into_iter()
                .map(|(name, text)| FixtureFile { name, text })
                .collect(),
        )
    }
}

/// Iterate over all symbol uses in the checked files.
fn uses(response: &GraphResponse) -> impl Iterator<Item = &Value> {
    response
        .files
        .iter()
        .flat_map(|f| f["Uses"].as_array().into_iter().flatten())
}

/// Collect errors from the checked files.
fn errors(response: &GraphResponse) -> Vec<&Value> {
    response
        .files
        .iter()
        .flat_map(|f| f["Diagnostics"].as_array().into_iter().flatten())
        .filter(|d| d["Severity"] == "Error")
        .collect()
}

fn binds(response: &GraphResponse, full_name: &str, assembly: &str) -> bool {
    uses(response).any(|u| u["FullName"] == full_name && u["Assembly"] == assembly)
}

/// List the elements left in `xs` after removing one occurrence per
/// matching element in `ys`.
fn unmatched(xs: &[Value], ys: &[Value]) -> Vec<String> {
    let mut pool: BTreeMap<String, usize> = BTreeMap::new();
    for y in ys {
        *pool.entry(y.to_string()).or_default() += 1;
    }
    xs.iter()
        .map(Value::to_string)
        .filter(|x| match pool.get_mut(x) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        })
        .collect()
}

/// Compare project diagnostics, then compare uses and
/// diagnostics file by file. Order matters for the files. For each
/// file, only the contents and number of occurrences must match.
fn answer_diff(source: &GraphResponse, dll: &GraphResponse) -> Vec<String> {
    let mut out = Vec::new();
    for x in unmatched(&source.diagnostics, &dll.diagnostics) {
        out.push(format!("project diagnostic only from source: {x}"));
    }
    for y in unmatched(&dll.diagnostics, &source.diagnostics) {
        out.push(format!("project diagnostic only with the DLL: {y}"));
    }
    if source.files.len() != dll.files.len() {
        out.push(format!(
            "{} files from source, {} with the DLL",
            source.files.len(),
            dll.files.len()
        ));
    }
    for (s, d) in source.files.iter().zip(&dll.files) {
        // Every record carries all three fields: a missing one is not an
        // empty one.
        let field_of = |record: &'_ Value, field: &str| -> Result<Vec<Value>, String> {
            record[field]
                .as_array()
                .cloned()
                .ok_or_else(|| format!("a file record has no {field} array: {record}"))
        };
        let (Some(path), Some(dll_path)) = (s["Path"].as_str(), d["Path"].as_str()) else {
            out.push(format!("a file record has no Path: {s} / {d}"));
            continue;
        };
        if path != dll_path {
            out.push(format!(
                "file {path} from source is {dll_path} with the DLL"
            ));
            continue;
        }
        for field in ["Diagnostics", "Uses"] {
            let (xs, ys) = match (field_of(s, field), field_of(d, field)) {
                (Ok(xs), Ok(ys)) => (xs, ys),
                (Err(e), _) | (_, Err(e)) => {
                    out.push(e);
                    continue;
                }
            };
            let (xs, ys) = (&xs, &ys);
            for x in unmatched(xs, ys) {
                out.push(format!("{path} {field} only from source: {x}"));
            }
            for y in unmatched(ys, xs) {
                out.push(format!("{path} {field} only with the DLL: {y}"));
            }
        }
    }
    out
}

/// The result of checking the consumer against the library's source,
/// along with any differences from checking it against the DLL.
struct ReferenceComparison {
    source: GraphResponse,
    /// Differences between results or violations of the test assumptions.
    problems: Vec<String>,
}

/// Compile the projects that `check` depends on, starting with their
/// dependencies. Every generated dependency must compile.
fn compile_closure(
    oracle: &mut ProjectGraphOracle,
    fixture: &ProjectGraphFixture,
    check: &PlainName,
) -> BTreeMap<PlainName, PathBuf> {
    let framework = framework_references();
    let mut compiled = BTreeMap::new();
    for q in fixture.closure(check) {
        let answer = oracle
            .compile(&fixture.compile_request(&q, framework, &compiled))
            .unwrap_or_else(|e| panic!("compile {q}: {e}"));
        let errors: Vec<&Value> = answer.errors().collect();
        assert!(errors.is_empty(), "{q} does not compile: {errors:#?}");
        let output = answer
            .output
            .unwrap_or_else(|| panic!("{q} compiled without an output"));
        assert!(output.is_file(), "{q}: no {}", output.display());
        compiled.insert(q, output);
    }
    compiled
}

/// Check the consumer twice. First read every dependency from
/// source without errors. The second should read them all as DLLs.
/// Report any differences in what FCS says about the consumer.
fn compare_source_and_dll_references(
    oracle: &mut ProjectGraphOracle,
    fixture: &ProjectGraphFixture,
    check: &PlainName,
) -> ReferenceComparison {
    let framework = framework_references();
    let compiled = compile_closure(oracle, fixture, check);
    let source = oracle
        .check(&fixture.request(check, framework, &BTreeMap::new()))
        .unwrap_or_else(|e| panic!("the source check of {check} failed: {e}"));
    let dll = oracle
        .check(&fixture.request(check, framework, &compiled))
        .unwrap_or_else(|e| panic!("the DLL check of {check} failed: {e}"));
    let mut problems = answer_diff(&source, &dll);
    let closure: BTreeSet<String> = fixture
        .closure(check)
        .iter()
        .map(|q| q.as_str().to_owned())
        .collect();
    let from_source: BTreeSet<String> = source.referenced.iter().map(|r| r.id.clone()).collect();
    if from_source != closure {
        problems.push(format!(
            "FCS read {from_source:?} from source. Expected the dependencies {closure:?}"
        ));
    }
    if !dll.referenced.is_empty() {
        problems.push("FCS read a project from source during the DLL check".to_owned());
    }
    for r in &source.referenced {
        problems.extend(r.errors().map(|e| format!("{} from source: {e}", r.id)));
    }
    ReferenceComparison { source, problems }
}

/// The default run's seed, fixed so it is the same run everywhere.
const DEFAULT_SEED: u64 = 0x005e_ed0f_5ce5;

/// How many cases the default run generates.
const DEFAULT_CASES: usize = 24;

/// The kinds of library symbols FCS must see in the default run.
/// A change here can mean we stopped generating a use or FCS stopped
/// resolving it. Even a complete set does not prove every use resolved.
const DEFAULT_CENSUS: &[&str] = &[
    "activepatterncase - -",
    "field field -",
    "member member -",
    "member member ctor",
    "member module -",
    "module - -",
    "namespace - -",
    "type - -",
    "unioncase - -",
];

/// Write the library, its consumer and any intermediate project.
/// Only the library defines [`LIBRARY_DEFINE`].
fn case_fixture(case: &Case) -> ProjectGraphFixture {
    let library = case.library.as_str();
    let mut projects = vec![FixtureProject {
        defines: vec![LIBRARY_DEFINE.to_owned()],
        ..project(library, library_files(case), &[])
    }];
    let consumer_refs: Vec<&str> = match middle_files(case) {
        Some((middle, files)) => {
            projects.push(project(&middle, files, &[library]));
            vec![case.middle.as_deref().expect("a middle case")]
        }
        None => vec![library],
    };
    projects.push(project(
        &case.consumer,
        consumer_files(case),
        &consumer_refs,
    ));
    ProjectGraphFixture::materialise(projects).expect("a generated graph")
}

/// Return the one-based line numbers where FCS reported errors.
fn error_lines(answer: &GraphResponse) -> BTreeSet<u64> {
    errors(answer)
        .into_iter()
        .filter_map(|d| d["Range"]["Start"]["Line"].as_u64())
        .collect()
}

/// Group uses by symbol kind, value kind and whether the use calls
/// a constructor. A dash represents an absent value kind.
fn census_key(record: &Value) -> String {
    format!(
        "{} {} {}",
        record["SymbolKind"].as_str().unwrap_or("?"),
        record["Value"]["Kind"].as_str().unwrap_or("-"),
        if record["IsConstructor"] == true {
            "ctor"
        } else {
            "-"
        }
    )
}

/// Compare source and DLL references for each seed and index. Require
/// the consumer to resolve the library's known exports. When
/// `pinned_census` is present, check the exact set of kinds it uses too.
fn compare_generated_references(cases: &[(u64, usize)], pinned_census: Option<&[&str]>) {
    println!(
        "Comparing source and DLL references in {} generated cases: {cases:?}",
        cases.len()
    );
    let mut oracle = ProjectGraphOracle::default();
    let mut failures = Vec::new();
    let mut census: BTreeSet<String> = BTreeSet::new();
    for &(seed, i) in cases {
        let case = generate(seed, i);
        let fixture = case_fixture(&case);
        let ReferenceComparison {
            source,
            mut problems,
        } = compare_source_and_dll_references(&mut oracle, &fixture, &name(&case.consumer));
        // Each of these names is unique, so we know where it must resolve.
        let anchor = format!("{}.anchor", anchor_module(&case));
        if !binds(&source, &anchor, &case.library) {
            problems.push(format!(
                "`{ANCHOR_USE}{anchor}` does not bind into {}",
                case.library
            ));
        }
        // Check the expected type as well as agreement. Both checks
        // could otherwise pass after losing the same define.
        let defined = format!("{}.defined", anchor_module(&case));
        let defined_type = uses(&source)
            .find(|u| {
                u["FullName"] == defined.as_str()
                    && u["Assembly"] == case.library.as_str()
                    && u["IsFromDefinition"] == false
            })
            .and_then(|u| u["Value"]["TypeCanon"].as_str());
        if defined_type != Some("System.Int32") {
            problems.push(format!(
                "expected `{DEFINED_USE}{defined}` to resolve to an int in {} with {LIBRARY_DEFINE} defined. Got {defined_type:?}",
                case.library
            ));
        }
        if let Some(middle) = &case.middle
            && !binds(&source, &format!("{middle}.token"), middle)
        {
            problems.push(format!("`{middle}.token` does not bind into {middle}"));
        }
        let into_a: Vec<&Value> = uses(&source)
            .filter(|u| u["Assembly"] == case.library.as_str())
            .collect();
        if into_a.is_empty() {
            problems.push(format!(
                "FCS reported no uses of symbols from {}",
                case.library
            ));
        }
        census.extend(into_a.into_iter().map(census_key));
        if !problems.is_empty() {
            let sources: String = library_files(&case)
                .into_iter()
                .chain(middle_files(&case).into_iter().flat_map(|(_, f)| f))
                .chain(consumer_files(&case))
                .map(|(n, t)| format!("--- {n}\n{t}"))
                .collect();
            failures.push(format!(
                "case {i} of seed {seed:#x}:\n  {}\n{sources}",
                problems.join("\n  ")
            ));
        }
    }
    println!("kinds of library symbols the consumer used: {census:?}");
    if let Some(pinned) = pinned_census {
        let pinned: BTreeSet<String> = pinned.iter().map(|k| (*k).to_owned()).collect();
        if census != pinned {
            failures.push(format!(
                "the consumer used different kinds of library symbols. Missing {:?}, new {:?}",
                pinned.difference(&census).collect::<Vec<_>>(),
                census.difference(&pinned).collect::<Vec<_>>()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Check the default cases and the kinds of library symbols they use.
#[test]
#[ignore = "drives FCS; use --ignored for oracle smoke"]
fn source_references_equal_compiled_dlls_on_generated_graphs() {
    let cases: Vec<(u64, usize)> = (0..DEFAULT_CASES).map(|i| (DEFAULT_SEED, i)).collect();
    compare_generated_references(&cases, Some(DEFAULT_CENSUS));
}

/// Compare source and DLL references in 200 cases by default.
/// Set `BORZOI_SOURCE_REF_SEED` and `BORZOI_SOURCE_REF_CASES` to
/// choose a different seed and number of cases.
#[test]
#[ignore = "deep: hundreds of FCS compiles; run by hand"]
fn deep_source_references_equal_compiled_dlls_on_generated_graphs() {
    let seed = std::env::var("BORZOI_SOURCE_REF_SEED").map_or(DEFAULT_SEED, |s| {
        s.parse().expect("BORZOI_SOURCE_REF_SEED is a u64")
    });
    let count = std::env::var("BORZOI_SOURCE_REF_CASES").map_or(200, |s| {
        s.parse().expect("BORZOI_SOURCE_REF_CASES is a count")
    });
    let cases: Vec<(u64, usize)> = (0..count).map(|i| (seed, i)).collect();
    compare_generated_references(&cases, None);
}

/// Check that the default cases include every kind of declaration
/// and vary what the consumer can see. This test needs no FCS process.
#[test]
fn the_generated_graphs_cover_every_declaration_kind() {
    let mut seen = BTreeSet::new();
    for i in 0..DEFAULT_CASES {
        seen.extend(kinds(&generate(DEFAULT_SEED, i)));
    }
    let want = [
        "namespace",
        "module",
        "auto-open module",
        "rqa module",
        "value",
        "literal",
        "function",
        "compiled-name function",
        "active pattern",
        "record",
        "union",
        "class",
        "interface",
        "enum",
        "delegate",
        "struct",
        "abbreviation",
        "exception",
        "measure",
        "optional extension",
        "C#-style extension",
        "fsi-hidden item",
        "internal item",
        "IVT to the consumer",
        "IVT to another assembly",
        "assembly-level auto-open",
        "transitive reference through a middle project",
    ];
    let missing: Vec<&str> = want.iter().copied().filter(|k| !seen.contains(k)).collect();
    assert!(
        missing.is_empty(),
        "never generated: {missing:?}; seen {seen:?}"
    );
}

/// An internal value is visible to the consumer only when the library's
/// `InternalsVisibleTo` attribute names the consumer's assembly.
#[test]
#[ignore = "drives FCS; use --ignored for oracle smoke"]
fn a_friend_binds_an_internal_only_under_its_assembly_name() {
    let friend = |assembly: &str| {
        let library = project(
            "Ay",
            vec![(
                "Lib.fs".into(),
                "namespace Alpha\n\nmodule internal Hidden =\n    let secret = 42\n\n\
                 module Visible =\n    let shown = 1\n\n\
                 module Attributes =\n    \
                 [<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"Bee\")>]\n    \
                 do ()\n"
                    .into(),
            )],
            &[],
        );
        let consumer = FixtureProject {
            assembly_name: name(assembly),
            ..project(
                "Bee",
                vec![(
                    "Use.fs".into(),
                    "module Use\n\nlet s = Alpha.Hidden.secret\nlet v = Alpha.Visible.shown\n"
                        .into(),
                )],
                &["Ay"],
            )
        };
        ProjectGraphFixture::materialise(vec![library, consumer]).expect("a graph")
    };
    let mut oracle = ProjectGraphOracle::default();
    let named = compare_source_and_dll_references(&mut oracle, &friend("Bee"), &name("Bee"));
    assert!(named.problems.is_empty(), "{}", named.problems.join("\n"));
    assert!(
        binds(&named.source, "Alpha.Hidden.secret", "Ay"),
        "{:#?}",
        named.source
    );
    assert!(
        errors(&named.source).is_empty() && named.source.errors().next().is_none(),
        "{:#?}",
        named.source
    );

    let other = compare_source_and_dll_references(&mut oracle, &friend("NotBee"), &name("Bee"));
    assert!(other.problems.is_empty(), "{}", other.problems.join("\n"));
    assert!(
        error_lines(&other.source).contains(&3),
        "under another assembly name the internal is inaccessible: {:#?}",
        other.source
    );
}

/// When two references define the same name, FCS selects the later one.
/// Check that the order still decides the result for every combination
/// of source and DLL references.
#[test]
#[ignore = "drives FCS; use --ignored for oracle smoke"]
fn a_reference_from_source_keeps_its_place_in_the_order() {
    let declares = |n: &str| {
        project(
            n,
            vec![(
                "Lib.fs".into(),
                format!("namespace Duplicate\n\nmodule Mod =\n    let x = \"{n}\"\n"),
            )],
            &[],
        )
    };
    let fixture = ProjectGraphFixture::materialise(vec![
        declares("Ay"),
        declares("Zed"),
        project(
            "App",
            vec![(
                "Use.fs".into(),
                "module Use\n\nlet y = Duplicate.Mod.x\n".into(),
            )],
            &["Ay", "Zed"],
        ),
    ])
    .expect("a graph");
    let mut oracle = ProjectGraphOracle::default();
    let compiled = compile_closure(&mut oracle, &fixture, &name("App"));
    let framework = framework_references();
    for from_dll in [
        BTreeMap::new(),
        compiled.clone(),
        compiled
            .iter()
            .filter(|(q, _)| q.as_str() == "Ay")
            .map(|(q, p)| (q.clone(), p.clone()))
            .collect(),
        compiled
            .iter()
            .filter(|(q, _)| q.as_str() == "Zed")
            .map(|(q, p)| (q.clone(), p.clone()))
            .collect(),
    ] {
        let answer = oracle
            .check(&fixture.request(&name("App"), framework, &from_dll))
            .expect("the graph oracle answers");
        let dlls: Vec<&str> = from_dll.keys().map(PlainName::as_str).collect();
        assert!(
            binds(&answer, "Duplicate.Mod.x", "Zed") && !binds(&answer, "Duplicate.Mod.x", "Ay"),
            "with {dlls:?} as DLLs, the later reference wins: {answer:#?}"
        );
    }
}

/// FCS defines `EDITING` for a single-file check. When checking the
/// whole project it must report the same branches the compiler uses,
/// even when `#if EDITING` changes declarations in both projects.
#[test]
#[ignore = "drives FCS; use --ignored for oracle smoke"]
fn file_records_read_the_branch_the_build_compiled() {
    let fixture = ProjectGraphFixture::materialise(vec![
        project(
            "Lib",
            vec![(
                "Lib.fs".into(),
                "module Lib\n\n#if EDITING\nlet x = \"\"\n#else\nlet x = 1\n#endif\n".into(),
            )],
            &[],
        ),
        project(
            "App",
            vec![(
                "App.fs".into(),
                "module App\n\n#if EDITING\nlet onlyEditing : string = Lib.x\n#else\nlet onlyBuild : int = Lib.x\n#endif\n"
                    .into(),
            )],
            &["Lib"],
        ),
    ])
    .expect("a graph");
    let mut oracle = ProjectGraphOracle::default();
    let ReferenceComparison {
        source, problems, ..
    } = compare_source_and_dll_references(&mut oracle, &fixture, &name("App"));
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    assert!(
        errors(&source).is_empty() && source.errors().next().is_none(),
        "no record holds an error: {source:#?}"
    );
    let named = |n: &str| uses(&source).any(|u| u["FullName"] == format!("App.{n}"));
    assert!(
        named("onlyBuild"),
        "the compiled branch is recorded: {source:#?}"
    );
    assert!(
        !named("onlyEditing"),
        "the EDITING branch is not: {source:#?}"
    );
}

/// Restore the modification time of `path` to `stamp`.
fn set_modified(path: &Path, stamp: std::time::SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(stamp))
        .unwrap_or_else(|e| panic!("put {}'s timestamp back: {e}", path.display()));
}

/// Rewrite a referenced source file or DLL and restore its original
/// timestamp. The next check must use the new contents even when we
/// reuse the same FCS process.
#[test]
#[ignore = "drives FCS; use --ignored for oracle smoke"]
fn a_rewritten_reference_is_read_afresh_whatever_its_timestamp() {
    let lib = |ty: &str, value: &str| {
        project(
            "Lib",
            vec![(
                "Lib.fs".into(),
                format!("module Lib\n\nlet x : {ty} = {value}\n"),
            )],
            &[],
        )
    };
    let app = || {
        project(
            "App",
            vec![("Use.fs".into(), "module Use\n\nlet y = Lib.x\n".into())],
            &["Lib"],
        )
    };
    let fixture = ProjectGraphFixture::materialise(vec![lib("int", "1"), app()]).expect("a graph");
    let rewritten =
        ProjectGraphFixture::materialise(vec![lib("string", "\"\""), app()]).expect("a graph");
    let type_of_x = |answer: &GraphResponse| -> String {
        uses(answer)
            .find(|u| u["FullName"] == "Lib.x" && u["IsFromDefinition"] == false)
            .and_then(|u| u["Value"]["TypeCanon"].as_str())
            .unwrap_or_else(|| panic!("no typed use of Lib.x: {answer:#?}"))
            .to_owned()
    };
    let mut oracle = ProjectGraphOracle::default();
    let framework = framework_references();
    let compiled = compile_closure(&mut oracle, &fixture, &name("App"));
    let source = fixture.request(&name("App"), framework, &BTreeMap::new());
    let dll = fixture.request(&name("App"), framework, &compiled);
    let mut check = |request| type_of_x(&oracle.check(request).expect("the graph oracle answers"));
    assert!(check(&source).contains("Int32"));
    assert!(check(&dll).contains("Int32"));

    let lib_fs = fixture.paths(&name("Lib")).remove(0);
    let stamp = std::fs::metadata(&lib_fs)
        .and_then(|m| m.modified())
        .expect("a timestamp");
    std::fs::write(&lib_fs, "module Lib\n\nlet x : string = \"\"\n").expect("rewrite");
    set_modified(&lib_fs, stamp);
    let after = check(&source);
    assert!(
        after.contains("String"),
        "the source rewrite must be seen: {after}"
    );

    let mut other = ProjectGraphOracle::default();
    let rewritten_dll = compile_closure(&mut other, &rewritten, &name("App"));
    let dll_path = &compiled[&name("Lib")];
    let stamp = std::fs::metadata(dll_path)
        .and_then(|m| m.modified())
        .expect("a timestamp");
    std::fs::copy(&rewritten_dll[&name("Lib")], dll_path).expect("rewrite the DLL");
    set_modified(dll_path, stamp);
    let after = check(&dll);
    assert!(
        after.contains("String"),
        "the DLL rewrite must be seen: {after}"
    );

    // Two compiles in a row, the reference rewritten between them and no
    // check to clear anything: the second must see the rewrite too.
    let pinned = ProjectGraphFixture::materialise(vec![
        lib("int", "1"),
        project(
            "Pin",
            vec![(
                "Pin.fs".into(),
                "module Pin\n\nlet y : int = Lib.x\n".into(),
            )],
            &["Lib"],
        ),
    ])
    .expect("a graph");
    let mut two = ProjectGraphOracle::default();
    let compiled = compile_closure(&mut two, &pinned, &name("Pin"));
    let pin = pinned.compile_request(&name("Pin"), framework, &compiled);
    let first = two.compile(&pin).expect("the compiler answers");
    assert_eq!(first.errors().count(), 0, "{first:#?}");
    let dll_path = &compiled[&name("Lib")];
    let stamp = std::fs::metadata(dll_path)
        .and_then(|m| m.modified())
        .expect("a timestamp");
    // A new file renamed into place: a reader still holding the old one (a
    // cache the request failed to clear) keeps its old bytes.
    let fresh = dll_path.with_extension("new");
    std::fs::copy(&rewritten_dll[&name("Lib")], &fresh).expect("write the new DLL");
    std::fs::rename(&fresh, dll_path).expect("rename it into place");
    set_modified(dll_path, stamp);
    let second = two.compile(&pin).expect("the compiler answers");
    assert!(
        second.errors().count() > 0,
        "the second compile must read the rewritten DLL, where `x` is a string: {second:#?}"
    );
}

/// Reject references whose identity is ambiguous or unverifiable.
/// Examples include references to the same assembly by source and DLL,
/// a missing DLL, a file whose name disagrees with its assembly manifest
/// and a named pipe ending in `.dll`. The check must also reject duplicate
/// source paths and line directives that make locations ambiguous.
#[test]
#[ignore = "drives FCS; use --ignored for oracle smoke"]
fn the_oracle_refuses_references_it_cannot_identify() {
    let fixture = ProjectGraphFixture::materialise(vec![
        project(
            "Lib",
            vec![("Lib.fs".into(), "module Lib\n\nlet x = 1\n".into())],
            &[],
        ),
        project(
            "App",
            vec![("Use.fs".into(), "module Use\n\nlet y = Lib.x\n".into())],
            &["Lib"],
        ),
    ])
    .expect("a graph");
    let mut oracle = ProjectGraphOracle::default();
    let compiled = compile_closure(&mut oracle, &fixture, &name("App"));
    let valid: Value = serde_json::from_str(
        &fixture
            .request(&name("App"), framework_references(), &BTreeMap::new())
            .to_json_line(),
    )
    .expect("json");
    assert!(oracle.check_value(&valid).is_ok());
    // App references Lib's DLL and Lib from source.
    let mut both = valid.clone();
    let lib_dll = compiled[&name("Lib")].to_str().expect("UTF-8").to_owned();
    both["projects"][1]["references"]
        .as_array_mut()
        .expect("references")
        .insert(0, serde_json::json!({ "dll": lib_dll }));
    match oracle.check_value(&both) {
        Err(FcsInvokeError::Refused(why)) if why.contains("assembly") => {}
        other => panic!("two references of assembly Lib must be refused: {other:?}"),
    }
    // FSharp.Core named by a path that does not exist.
    let mut missing = valid.clone();
    for r in missing["projects"][1]["references"]
        .as_array_mut()
        .expect("references")
    {
        if r["dll"]
            .as_str()
            .is_some_and(|p| p.ends_with("/FSharp.Core.dll"))
        {
            r["dll"] = Value::String("/nonexistent/FSharp.Core.dll".to_owned());
        }
    }
    match oracle.check_value(&missing) {
        Err(FcsInvokeError::Refused(why)) if why.contains("does not exist") => {}
        other => panic!("a missing DLL must be refused: {other:?}"),
    }
    // Lib's DLL under another file name, beside Lib from source.
    let renamed = compiled[&name("Lib")].with_file_name("Renamed.dll");
    std::fs::copy(&compiled[&name("Lib")], &renamed).expect("copy the DLL");
    let mut aliased = valid.clone();
    aliased["projects"][1]["references"]
        .as_array_mut()
        .expect("references")
        .insert(
            0,
            serde_json::json!({ "dll": renamed.to_str().expect("UTF-8") }),
        );
    match oracle.check_value(&aliased) {
        Err(FcsInvokeError::Refused(why)) if why.contains("is assembly Lib") => {}
        other => panic!("a DLL named apart from its manifest must be refused: {other:?}"),
    }
    let mut compile = valid.clone();
    compile["op"] = Value::String("compile".to_owned());
    match oracle.check_value(&compile) {
        Err(FcsInvokeError::Refused(why)) if why.contains("must be a check") => {}
        other => panic!("a raw request is only a check: {other:?}"),
    }
    // A FIFO named like a DLL: refused before anything opens it.
    let fifo = fixture.root().join("Fifo.dll");
    let mut mkfifo = std::process::Command::new("mkfifo");
    mkfifo.arg(&fifo);
    let made = borzoi_spawn::BoundedCommand::new(mkfifo)
        .run()
        .expect("run mkfifo");
    assert!(made.status.success(), "mkfifo: {made:?}");
    let mut piped = valid.clone();
    piped["projects"][1]["references"]
        .as_array_mut()
        .expect("references")
        .insert(
            0,
            serde_json::json!({ "dll": fifo.to_str().expect("UTF-8") }),
        );
    // A regressed oracle would open the FIFO and wait for a writer, so the
    // probe runs on its own oracle with a short budget.
    let mut probe = ProjectGraphOracle::with_timeout(std::time::Duration::from_secs(120));
    match probe.check_value(&piped) {
        Err(FcsInvokeError::Refused(why)) if why.contains("not a regular file") => {}
        other => panic!("a FIFO must be refused unopened: {other:?}"),
    }
    // Two sources FCS takes for one file (they differ by a soft hyphen).
    let use_fs = fixture.paths(&name("App")).remove(0);
    let conflated = use_fs.with_file_name("U\u{ad}se.fs");
    std::fs::write(&conflated, "module Use2\n").expect("write the second source");
    let mut twice = valid.clone();
    twice["projects"][1]["sources"]
        .as_array_mut()
        .expect("sources")
        .push(Value::String(conflated.to_str().expect("UTF-8").to_owned()));
    match oracle.check_value(&twice) {
        Err(FcsInvokeError::Refused(why)) if why.contains("one file to FCS") => {}
        other => panic!("sources FCS conflates must be refused: {other:?}"),
    }
    // A reference set missing the primary assembly: FCS would find one by
    // itself, so the oracle refuses what it resolved beyond the request.
    let mut short = valid.clone();
    short["projects"][1]["references"]
        .as_array_mut()
        .expect("references")
        .retain(|r| {
            !r["dll"]
                .as_str()
                .is_some_and(|p| p.ends_with("/System.Runtime.dll"))
        });
    for p in short["projects"].as_array_mut().expect("projects") {
        p["references"]
            .as_array_mut()
            .expect("references")
            .retain(|r| {
                !r["dll"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("/System.Runtime.dll"))
            });
    }
    match oracle.check_value(&short) {
        Err(FcsInvokeError::Refused(why)) if why.contains("does not name") => {}
        other => panic!("an assembly FCS resolved by itself must be refused: {other:?}"),
    }
    // A FIFO named like a source.
    let fifo_fs = fixture.root().join("Fifo.fs");
    let mut mkfifo = std::process::Command::new("mkfifo");
    mkfifo.arg(&fifo_fs);
    let made = borzoi_spawn::BoundedCommand::new(mkfifo)
        .run()
        .expect("run mkfifo");
    assert!(made.status.success(), "mkfifo: {made:?}");
    let mut piped_source = valid.clone();
    piped_source["projects"][1]["sources"]
        .as_array_mut()
        .expect("sources")
        .insert(
            0,
            Value::String(fifo_fs.to_str().expect("UTF-8").to_owned()),
        );
    match probe.check_value(&piped_source) {
        Err(FcsInvokeError::Refused(why)) if why.contains("not a regular file") => {}
        other => panic!("a FIFO source must be refused unopened: {other:?}"),
    }
    // A line directive, which moves the ranges the check reports elsewhere.
    std::fs::write(&use_fs, "module Use\n\n# 1 \"Other.fs\"\nlet y = Lib.x\n").expect("rewrite");
    match oracle.check_value(&valid) {
        Err(FcsInvokeError::Refused(why)) if why.contains("line directive") => {}
        other => panic!("a line directive must be refused: {other:?}"),
    }
}

/// FCS must import every project the request references, even if
/// the consumer uses none of its declarations.
#[test]
#[ignore = "drives FCS; use --ignored for oracle smoke"]
fn an_unused_reference_is_imported_from_source() {
    let fixture = ProjectGraphFixture::materialise(vec![
        project(
            "Lib",
            vec![("Lib.fs".into(), "module Lib\n\nlet x = 1\n".into())],
            &[],
        ),
        project(
            "App",
            vec![("Use.fs".into(), "module Use\n\nlet y = 2\n".into())],
            &["Lib"],
        ),
    ])
    .expect("a graph");
    let mut oracle = ProjectGraphOracle::default();
    let ReferenceComparison { source, problems } =
        compare_source_and_dll_references(&mut oracle, &fixture, &name("App"));
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    assert_eq!(source.referenced.len(), 1, "{source:#?}");
}

/// Compile an executable using the same argument template as for libraries.
#[test]
#[ignore = "drives FCS; use --ignored for oracle smoke"]
fn an_executable_compiles() {
    let fixture = ProjectGraphFixture::materialise(vec![FixtureProject {
        target: Target::Exe,
        ..project(
            "Tool",
            vec![(
                "Main.fs".into(),
                "module Main\n\n[<EntryPoint>]\nlet main _ = 0\n".into(),
            )],
            &[],
        )
    }])
    .expect("a graph");
    let answer = ProjectGraphOracle::default()
        .compile(&fixture.compile_request(&name("Tool"), framework_references(), &BTreeMap::new()))
        .expect("the compiler answers");
    assert_eq!(answer.errors().count(), 0, "{answer:#?}");
    assert!(
        answer.output.as_ref().is_some_and(|o| o.is_file()),
        "{answer:#?}"
    );
}

/// Reject a build that would depend on an assembly missing from the
/// request, even if the compiler can find `System.Runtime` on its own.
#[test]
#[ignore = "drives FCS; use --ignored for oracle smoke"]
fn a_compile_refuses_an_assembly_the_request_does_not_name() {
    let fixture = ProjectGraphFixture::materialise(vec![project(
        "Lib",
        vec![("Lib.fs".into(), "module Lib\n\nlet y = 1\n".into())],
        &[],
    )])
    .expect("a graph");
    let short: Vec<PathBuf> = framework_references()
        .iter()
        .filter(|p| !p.ends_with("System.Runtime.dll"))
        .cloned()
        .collect();
    assert!(
        short.len() < framework_references().len(),
        "System.Runtime is in the reference set"
    );
    // A good compile first, whose DLL the refused one must leave in place.
    let mut oracle = ProjectGraphOracle::default();
    let good = oracle
        .compile(&fixture.compile_request(&name("Lib"), framework_references(), &BTreeMap::new()))
        .expect("the compiler answers")
        .output
        .expect("a DLL");
    let before = std::fs::read(&good).expect("read the DLL");
    match oracle.compile(&fixture.compile_request(&name("Lib"), &short, &BTreeMap::new())) {
        Err(FcsInvokeError::Refused(why)) if why.contains("does not name") => {}
        other => panic!(
            "a compile against an assembly the request leaves out must be refused: {other:?}"
        ),
    }
    assert_eq!(
        std::fs::read(&good).expect("read the DLL"),
        before,
        "a refused compile leaves the earlier DLL in place"
    );
    // A source error does not turn the refusal into ordinary diagnostics:
    // the compile takes the check's verdict before compiling.
    let lib_fs = fixture.paths(&name("Lib")).remove(0);
    std::fs::write(&lib_fs, "module Lib\n\nlet y : int = \"\"\n").expect("break Lib");
    match oracle.compile(&fixture.compile_request(&name("Lib"), &short, &BTreeMap::new())) {
        Err(FcsInvokeError::Refused(why)) if why.contains("does not name") => {}
        other => panic!("a broken compile against a short reference set is refused too: {other:?}"),
    }
}

/// A failed build must report no output, even if a previous build
/// left a DLL at the requested path.
#[test]
#[ignore = "drives FCS; use --ignored for oracle smoke"]
fn a_failed_compile_names_no_output() {
    let fixture = ProjectGraphFixture::materialise(vec![
        project(
            "Lib",
            vec![("Lib.fs".into(), "module Lib\n\nlet x = 1\n".into())],
            &[],
        ),
        project(
            "App",
            vec![("Use.fs".into(), "module Use\n\nlet y = Lib.x\n".into())],
            &["Lib"],
        ),
    ])
    .expect("a graph");
    let mut oracle = ProjectGraphOracle::default();
    let compiled = compile_closure(&mut oracle, &fixture, &name("App"));
    assert!(compiled[&name("Lib")].is_file());
    let lib_fs = fixture.paths(&name("Lib")).remove(0);
    std::fs::write(&lib_fs, "module Lib\n\nlet x : int = \"\"\n").expect("break Lib");
    let answer = oracle
        .compile(&fixture.compile_request(&name("Lib"), framework_references(), &BTreeMap::new()))
        .expect("the compiler answers");
    assert!(answer.errors().count() > 0, "{answer:#?}");
    assert_eq!(answer.output, None, "{answer:#?}");
}

/// Suppose a library exports a `List` module in a namespace that the
/// consumer opens. `List.mine` should resolve to the library and
/// `List.map` to FSharp.Core, whether FCS reads the source or the DLL.
#[test]
#[ignore = "drives FCS; use --ignored for oracle smoke"]
fn a_referenced_projects_own_list_module_binds_beside_fsharp_core() {
    let fixture = ProjectGraphFixture::materialise(vec![
        project(
            "Lib",
            vec![(
                "Lib.fs".into(),
                "namespace Lib\n\nmodule List =\n    let mine (x: int) = x\n\nmodule Seq =\n    let ours (x: int) = x\n"
                    .into(),
            )],
            &[],
        ),
        project(
            "App",
            vec![(
                "Use.fs".into(),
                "module Use\n\nopen Lib\n\nlet a = List.mine 1\nlet b = List.map id [ 1 ]\n\
                 let c = Seq.ours 1\nlet d = Seq.length [ 1 ]\n"
                    .into(),
            )],
            &["Lib"],
        ),
    ])
    .expect("a graph");
    let mut oracle = ProjectGraphOracle::default();
    let ReferenceComparison {
        source, problems, ..
    } = compare_source_and_dll_references(&mut oracle, &fixture, &name("App"));
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    assert!(
        errors(&source).is_empty() && source.errors().next().is_none(),
        "{source:#?}"
    );
    assert!(binds(&source, "Lib.List.mine", "Lib"), "{source:#?}");
    assert!(binds(&source, "Lib.Seq.ours", "Lib"), "{source:#?}");
    assert!(
        binds(
            &source,
            "Microsoft.FSharp.Collections.ListModule.map",
            "FSharp.Core"
        ) || uses(&source).any(|u| u["Assembly"] == "FSharp.Core"
            && u["FullName"]
                .as_str()
                .is_some_and(|n| n.ends_with("List.map"))),
        "List.map binds into FSharp.Core: {source:#?}"
    );
}
