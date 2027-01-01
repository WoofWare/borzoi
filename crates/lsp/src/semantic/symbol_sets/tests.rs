//! The claim everything over symbol sets rests on (`docs/symbol-sets-plan.md`,
//! step 3): over generated projects, each with a real symbol set the build
//! might use, the real set agrees with one found set on every name that any
//! set's parse reads, and each file parses the same under that set as under
//! the real symbols.
//!
//! The files nest `#if`s over names the project defines, names no build
//! defines, and names the build may add (so undecided), combined with `!`,
//! `&&` and `||`, with `#else`, and with `#elif` where the project's language
//! version has it. A name read only inside a region another name switches on
//! is found only by the closure's later rounds, and the generator is held to
//! reaching that.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;

use borzoi_cst::language_version::LanguageFeature;
use proptest::prelude::*;
use tempfile::TempDir;

use super::*;
use crate::inbox::{Watch, never_superseded};
use crate::parses::ParseMemo;
use crate::project_deferral::{FoldOutcome, FoldRefusal};
use crate::semantic::{FoldKey, ProjectId, SemanticState};
use crate::workspace::Workspace;

/// A name the project defines.
const DEFINED: &str = "FOO";
/// A name no build of the project defines.
const UNDEFINED: &str = "BAR";
/// Names the build may add, so undecided. There are more than
/// [`MOST_UNDECIDED_NAMES`], so a file can read too many.
const UNDECIDED: [&str; 6] = [
    "NET6_0_OR_GREATER",
    "NET8_0",
    "TRACE",
    "NULLABLE",
    "NETSTANDARD2_0",
    "NET472",
];

fn name(i: usize) -> &'static str {
    match i {
        0 => DEFINED,
        1 => UNDEFINED,
        i => UNDECIDED[(i - 2) % UNDECIDED.len()],
    }
}

/// An `#if` condition.
#[derive(Debug, Clone)]
enum Cond {
    Name(usize),
    Not(Box<Cond>),
    And(Box<Cond>, Box<Cond>),
    Or(Box<Cond>, Box<Cond>),
}

impl Cond {
    fn text(&self) -> String {
        match self {
            Cond::Name(i) => name(*i).to_string(),
            Cond::Not(c) => format!("!({})", c.text()),
            Cond::And(a, b) => format!("({} && {})", a.text(), b.text()),
            Cond::Or(a, b) => format!("({} || {})", a.text(), b.text()),
        }
    }
}

/// A line of a file: a binding, or an `#if` with its branches.
#[derive(Debug, Clone)]
enum Item {
    Let,
    If {
        cond: Cond,
        then: Vec<Item>,
        elifs: Vec<(Cond, Vec<Item>)>,
        otherwise: Option<Vec<Item>>,
    },
}

fn cond() -> impl Strategy<Value = Cond> {
    (0..2 + UNDECIDED.len())
        .prop_map(Cond::Name)
        .prop_recursive(2, 6, 2, |inner| {
            prop_oneof![
                inner.clone().prop_map(|c| Cond::Not(Box::new(c))),
                (inner.clone(), inner.clone())
                    .prop_map(|(a, b)| Cond::And(Box::new(a), Box::new(b))),
                (inner.clone(), inner).prop_map(|(a, b)| Cond::Or(Box::new(a), Box::new(b))),
            ]
        })
}

fn items() -> impl Strategy<Value = Vec<Item>> {
    let leaf = Just(Item::Let);
    let item = leaf.prop_recursive(3, 12, 3, |inner| {
        let block = prop::collection::vec(inner, 0..3);
        (
            cond(),
            block.clone(),
            prop::collection::vec((cond(), block.clone()), 0..2),
            prop::option::of(block),
        )
            .prop_map(|(cond, then, elifs, otherwise)| Item::If {
                cond,
                then,
                elifs,
                otherwise,
            })
    });
    prop::collection::vec(item, 1..4)
}

/// `items` as F#. Each binding has a name of its own; an `#elif` is written
/// only where `elif` is set, and otherwise starts a nested `#if` in the
/// `#else` branch.
fn render(items: &[Item], elif: bool, out: &mut String, counter: &mut usize) {
    for item in items {
        match item {
            Item::Let => {
                *counter += 1;
                out.push_str(&format!("let v{counter} = {counter}\n"));
            }
            Item::If {
                cond,
                then,
                elifs,
                otherwise,
            } => {
                out.push_str(&format!("#if {}\n", cond.text()));
                render(then, elif, out, counter);
                let mut nested = 0;
                for (cond, block) in elifs {
                    if elif {
                        out.push_str(&format!("#elif {}\n", cond.text()));
                    } else {
                        out.push_str(&format!("#else\n#if {}\n", cond.text()));
                        nested += 1;
                    }
                    render(block, elif, out, counter);
                }
                if let Some(block) = otherwise {
                    out.push_str("#else\n");
                    render(block, elif, out, counter);
                }
                for _ in 0..nested {
                    out.push_str("#endif\n");
                }
                out.push_str("#endif\n");
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Case {
    files: Vec<Vec<Item>>,
    /// Which undecided names the real build defines.
    real: Vec<bool>,
    /// Whether the project asks for F# 10, which has no `#elif`.
    lang_10: bool,
}

fn case() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec(items(), 1..4),
        prop::collection::vec(any::<bool>(), UNDECIDED.len()),
        any::<bool>(),
    )
        .prop_map(|(files, real, lang_10)| Case {
            files,
            real,
            lang_10,
        })
}

/// What the generated cases reached, summed over them.
#[derive(Debug, Default)]
struct Exercised {
    /// Projects whose files read no undecided name.
    none: u64,
    /// Projects whose sets were found, with an undecided name read.
    found: u64,
    /// Found where a name was read only under a set that gives another a
    /// value: one the closure's later rounds found.
    found_later: u64,
    /// Projects that read too many names.
    too_many: u64,
    /// Files written with `#elif`.
    elif: u64,
}

fn run(case: &Case, exercised: &mut Exercised) -> Result<(), TestCaseError> {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let paths: Vec<_> = (0..case.files.len())
        .map(|i| tmp.path().join(format!("F{i}.fs")))
        .collect();
    let compile: String = (0..case.files.len())
        .map(|i| format!("<Compile Include=\"F{i}.fs\" />"))
        .collect();
    let lang = if case.lang_10 {
        "<LangVersion>10.0</LangVersion>"
    } else {
        ""
    };
    std::fs::write(
        &proj,
        format!(
            "<Project><PropertyGroup><DefineConstants>{DEFINED}</DefineConstants>{lang}</PropertyGroup><ItemGroup>{compile}</ItemGroup></Project>"
        ),
    )
    .unwrap();
    let mut ws = Workspace::default();
    let elif = ws
        .lang_version_for_project(&proj)
        .supports(LanguageFeature::PreprocessorElif);
    let mut texts = Vec::new();
    let mut counter = 0;
    for (items, path) in case.files.iter().zip(&paths) {
        let mut text = String::new();
        render(items, elif, &mut text, &mut counter);
        if elif && text.contains("#elif") {
            exercised.elif += 1;
        }
        std::fs::write(path, &text).unwrap();
        texts.push(text);
    }

    let mut sema = SemanticState::new();
    let docs = Vfs::new();
    let watch = Watch::unwatched();
    let served = ws.file_symbols_for_project(&proj);
    for undecided in UNDECIDED {
        prop_assert!(!served.decided.names(undecided), "{undecided} is undecided");
    }
    let (names, sets) = match verdict(&mut sema, &mut ws, &docs, &proj) {
        None => (BTreeSet::new(), vec![SymbolSet::served()]),
        Some(SymbolSetsVerdict::Tried { names }) => {
            let sets = every_set(&names);
            (names.into_iter().collect::<BTreeSet<_>>(), sets)
        }
        Some(SymbolSetsVerdict::TooMany { names }) => {
            prop_assert!(names.len() > MOST_UNDECIDED_NAMES);
            exercised.too_many += 1;
            return Ok(());
        }
        Some(SymbolSetsVerdict::TooDear { .. }) => {
            return Err(TestCaseError::fail("three files are never too many"));
        }
    };
    prop_assert_eq!(sets.len(), 1 << names.len());
    prop_assert_eq!(
        sets.iter().collect::<BTreeSet<_>>().len(),
        sets.len(),
        "the sets differ"
    );
    for name in &names {
        prop_assert!(!served.decided.names(name), "{name} is undecided");
    }
    // Under each set, every name every parse reads is decided.
    let mut read_under_first = BTreeSet::new();
    let mut read_under_any = BTreeSet::new();
    for (i, set) in sets.iter().enumerate() {
        let symbols = set.apply(served.clone());
        prop_assert_eq!(
            set.values().keys().collect::<BTreeSet<_>>(),
            names.iter().collect()
        );
        let parses = never_superseded(sema.parses_in(&proj, set, &mut ws, &docs, &watch))
            .expect("every found set folds");
        for source in parses.sources() {
            let parse = source.parse().expect("a parse");
            for read in &parse.preprocessor.queried_symbols {
                prop_assert!(symbols.decided.names(read), "{read} is read and undecided");
                if names.contains(read) {
                    if i == 0 {
                        read_under_first.insert(read.clone());
                    }
                    read_under_any.insert(read.clone());
                }
            }
        }
    }
    if names.is_empty() {
        exercised.none += 1;
    } else {
        exercised.found += 1;
        if read_under_first.len() < read_under_any.len() {
            exercised.found_later += 1;
        }
    }

    // The real build's symbols: the served ones, and the undecided names it
    // defines. The set that agrees with them on `names` parses every file as
    // they do.
    let real: HashSet<String> = served
        .symbols
        .iter()
        .cloned()
        .chain(
            UNDECIDED
                .iter()
                .zip(&case.real)
                .filter(|(_, defined)| **defined)
                .map(|(name, _)| name.to_string()),
        )
        .collect();
    let agreeing = SymbolSet::new(
        names
            .iter()
            .map(|name| (name.clone(), real.contains(name)))
            .collect(),
    );
    prop_assert!(sets.contains(&agreeing));
    let parses = never_superseded(sema.parses_in(&proj, &agreeing, &mut ws, &docs, &watch))
        .expect("the agreeing set folds")
        .clone();
    prop_assert_eq!(parses.paths(), &paths[..], "every generated file, in order");
    let mut memo = ParseMemo::default();
    for (source, text) in parses.sources().iter().zip(&texts) {
        let fresh = memo.parse(
            None,
            &Arc::from(text.as_str()),
            source.file_kind(),
            &real,
            source.lang(),
        );
        let (under_set, under_real) = (
            source.parse().expect("a parse"),
            fresh.parse().expect("a parse"),
        );
        prop_assert_eq!(
            under_set.root.structure(),
            under_real.root.structure(),
            "{}",
            text
        );
        prop_assert_eq!(&under_set.errors, &under_real.errors);
        prop_assert_eq!(
            &under_set.preprocessor.queried_symbols,
            &under_real.preprocessor.queried_symbols
        );
    }
    Ok(())
}

/// The claim, over generated projects, and the generator held to reaching
/// projects with no undecided name, with some, with one found only in a
/// later round, with too many, with too many parses, and with `#elif`.
#[test]
fn the_real_symbols_parse_as_one_found_set_does() {
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
    let mut runner = TestRunner::new_with_rng(
        Config {
            cases: 256,
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, &[12; 32]),
    );
    let exercised = RefCell::new(Exercised::default());
    runner
        .run(&case(), |case| run(&case, &mut exercised.borrow_mut()))
        .unwrap();
    let e = exercised.into_inner();
    eprintln!("{e:?}");
    assert!(
        e.none > 0 && e.found > 0 && e.found_later > 0 && e.too_many > 0 && e.elif > 0,
        "{e:?}"
    );
}

fn project(dir: &Path, defines: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let proj = dir.join("P.fsproj");
    let compile: String = files
        .iter()
        .map(|(name, _)| format!("<Compile Include=\"{name}\" />"))
        .collect();
    std::fs::write(
        &proj,
        format!("<Project><PropertyGroup>{defines}</PropertyGroup><ItemGroup>{compile}</ItemGroup></Project>"),
    )
    .unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    proj
}

/// What the refusal of `project`'s own fold says of its symbol sets, `None`
/// where it folds.
fn verdict(
    sema: &mut SemanticState,
    ws: &mut Workspace,
    docs: &Vfs,
    project: &Path,
) -> Option<SymbolSetsVerdict> {
    never_superseded(sema.parses_for_project_watched(project, ws, docs, &Watch::unwatched()));
    let id = ProjectId::new(project);
    match sema.fold_outcome(&id, ws.evaluation_id(&id)) {
        FoldOutcome::Refused(FoldRefusal::UndecidedSymbols { sets, .. }) => {
            sets.as_deref().cloned()
        }
        FoldOutcome::Succeeded => None,
        other => panic!("{other:?}"),
    }
}

/// The bound is on the sets times the files, whichever files read the names,
/// and on the names.
#[test]
fn the_bound_is_on_files_read() {
    let names = [
        "NET8_0",
        "TRACE",
        "NULLABLE",
        "NET472",
        "NET6_0",
        "NETSTANDARD2_0",
    ];
    // Names × files at the edges: 2ᵏ × n against 1,024, or 4n where that is
    // more, and more than 5 names whatever the files.
    for (k, n, tried) in [
        (5, 32, true),
        (5, 33, false),
        (4, 64, true),
        (4, 65, false),
        (3, 128, true),
        (3, 129, false),
        (2, 300, true),
        (1, 1000, true),
        (6, 1, false),
    ] {
        let first: String = names[..k]
            .iter()
            .map(|n| format!("#if {n}\n#endif\n"))
            .collect();
        let files: Vec<(String, String)> = (0..n)
            .map(|i| {
                (
                    format!("F{i}.fs"),
                    if i == 0 { first.clone() } else { String::new() },
                )
            })
            .collect();
        let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
        let tmp = TempDir::new().unwrap();
        let proj = project(tmp.path(), "", &files);
        let found = verdict(
            &mut SemanticState::new(),
            &mut Workspace::default(),
            &Vfs::new(),
            &proj,
        );
        assert_eq!(
            matches!(found, Some(SymbolSetsVerdict::Tried { .. })),
            tried,
            "{k} names, {n} files: {found:?}"
        );
    }
}

/// A `tracing` subscriber that cancels request 1 at its checkpoint numbered
/// `at` ([`crate::inbox::CHECKPOINT_EVENT`]), before that checkpoint reads
/// whether to stop.
struct CancelAt {
    at: usize,
    seen: std::sync::atomic::AtomicUsize,
    sender: crate::inbox::InboxSender,
}

impl tracing::Subscriber for CancelAt {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event() && metadata.name() == crate::inbox::CHECKPOINT_EVENT
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        let seen = 1 + self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if seen == self.at {
            self.sender
                .send(lsp_server::Message::Notification(
                    lsp_server::Notification::new(
                        "$/cancelRequest".to_string(),
                        lsp_types::CancelParams {
                            id: lsp_types::NumberOrString::Number(1),
                        },
                    ),
                ))
                .unwrap();
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// A scan cancelled at the checkpoint before a file ends there, having
/// scanned only the files before it; one let run scans each file once, and a
/// second request over the same texts scans none.
#[test]
fn a_scan_stops_at_its_checkpoint_and_scans_a_text_once() {
    let tmp = TempDir::new().unwrap();
    let files: Vec<(String, String)> = (0..5)
        .map(|i| (format!("F{i}.fs"), format!("#if NET{}_0\n#endif\n", i + 5)))
        .collect();
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
    let proj = project(tmp.path(), "", &files);
    let paths: Vec<PathBuf> = files
        .iter()
        .map(|(name, _)| tmp.path().join(name))
        .collect();
    let mut ws = Workspace::default();
    let decided = ws.file_symbols_for_project(&proj).decided;
    let docs = Vfs::new();
    for at in 1..=paths.len() {
        let (sender, inbox) = crate::inbox::channel(16);
        let (step, _) = inbox.begin_step(16);
        let watch = step.for_requests([lsp_server::RequestId::from(1)]);
        let subscriber = Arc::new(CancelAt {
            at,
            seen: std::sync::atomic::AtomicUsize::new(0),
            sender,
        });
        let mut scanned = ScannedNames::default();
        let found = tracing::subscriber::with_default(Arc::clone(&subscriber), || {
            symbol_sets(&paths, &decided, false, &docs, &mut scanned, &watch)
        });
        assert!(found.is_err(), "stopped at checkpoint {at}");
        assert_eq!(
            scanned.scanned(),
            at as u64 - 1,
            "files scanned before {at}"
        );
    }
    let mut scanned = ScannedNames::default();
    let watch = Watch::unwatched();
    let first = never_superseded(symbol_sets(
        &paths,
        &decided,
        false,
        &docs,
        &mut scanned,
        &watch,
    ));
    assert_eq!(scanned.scanned(), paths.len() as u64);
    let again = never_superseded(symbol_sets(
        &paths,
        &decided,
        false,
        &docs,
        &mut scanned,
        &watch,
    ));
    assert_eq!(again, first);
    assert_eq!(
        scanned.scanned(),
        paths.len() as u64,
        "no text is scanned twice"
    );
}

/// A request that folds a refused project again scans none of its unchanged
/// files, and an edit scans only the edited one.
#[test]
fn a_second_request_scans_no_unchanged_file() {
    let tmp = TempDir::new().unwrap();
    let proj = project(
        tmp.path(),
        "",
        &[("A.fs", "#if NET8_0\n#endif\n"), ("B.fs", "let b = 1\n")],
    );
    let uri =
        <lsp_types::Uri as crate::uri::UriExt>::from_file_path(tmp.path().join("B.fs")).unwrap();
    let mut ws = Workspace::default();
    let mut sema = SemanticState::new();
    let mut docs = Vfs::new();
    verdict(&mut sema, &mut ws, &docs, &proj);
    assert_eq!(sema.scanned_names.scanned(), 2);
    verdict(&mut sema, &mut ws, &docs, &proj);
    assert_eq!(sema.scanned_names.scanned(), 2, "nothing is scanned again");
    docs.insert(uri, "let b = 2\n".to_string());
    verdict(&mut sema, &mut ws, &docs, &proj);
    assert_eq!(sema.scanned_names.scanned(), 3, "the edited file only");
}

/// A fold of a project's own symbols looks through the caches for other
/// symbol sets' folds only where that project may hold some: refolding a
/// project with no undecided names, beside one with folds under its sets,
/// looks at no entry, and refolding the other one does.
#[test]
fn a_project_without_sets_drops_none_and_looks_at_none() {
    let tmp = TempDir::new().unwrap();
    let (with, without) = (tmp.path().join("With"), tmp.path().join("Without"));
    std::fs::create_dir_all(&with).unwrap();
    std::fs::create_dir_all(&without).unwrap();
    let with = project(&with, "", &[("A.fs", "#if NET8_0\n#endif\nlet a = 1\n")]);
    let without = project(&without, "", &[("B.fs", "let b = 1\n")]);
    let uri = |project: &Path, name: &str| {
        <lsp_types::Uri as crate::uri::UriExt>::from_file_path(project.with_file_name(name))
            .unwrap()
    };
    let mut ws = Workspace::default();
    let mut sema = SemanticState::new();
    let mut docs = Vfs::new();
    let Some(SymbolSetsVerdict::Tried { names }) = verdict(&mut sema, &mut ws, &docs, &with) else {
        panic!("tried")
    };
    for set in every_set(&names) {
        never_superseded(sema.resolved_prefix_in(
            &with,
            &set,
            usize::MAX,
            &mut ws,
            &docs,
            &Watch::unwatched(),
        ));
    }
    assert_eq!(verdict(&mut sema, &mut ws, &docs, &without), None);
    let swept = sema.sets_swept;
    // An edit makes the next fold of each project a fresh one.
    docs.insert(uri(&without, "B.fs"), "let b = 2\n".to_string());
    assert_eq!(verdict(&mut sema, &mut ws, &docs, &without), None);
    assert_eq!(
        sema.sets_swept, swept,
        "no other project's entries are looked at"
    );
    docs.insert(
        uri(&with, "A.fs"),
        "#if NET8_0\n#endif\nlet a = 2\n".to_string(),
    );
    verdict(&mut sema, &mut ws, &docs, &with);
    assert_eq!(
        sema.sets_swept,
        swept + 1,
        "the project with sets is looked through"
    );
}

/// Where the evaluation doubts the project's `LangVersion` (here, a value
/// with surrounding whitespace, which the compiler is handed as it stands),
/// no set is tried, and before any is read; the same project with a plain
/// value is tried.
#[test]
fn no_set_is_tried_where_the_language_version_is_in_doubt() {
    for (lang_version, tried) in [(" 8.0 ", false), ("8.0", true)] {
        let tmp = TempDir::new().unwrap();
        let proj = project(
            tmp.path(),
            &format!("<LangVersion>{lang_version}</LangVersion>"),
            &[("A.fs", "module A\n#if NET8_0\n#endif\nlet a = 1\n")],
        );
        let mut ws = Workspace::default();
        let mut sema = SemanticState::new();
        let docs = Vfs::new();
        let found = verdict(&mut sema, &mut ws, &docs, &proj);
        assert_eq!(
            matches!(found, Some(SymbolSetsVerdict::Tried { .. })),
            tried,
            "{lang_version:?}: {found:?}"
        );
        if !tried {
            assert_eq!(found, None, "{lang_version:?}");
            assert_eq!(sema.scanned_names.scanned(), 0, "nothing is scanned");
        }
    }
}

/// Undecided names of more than [`MOST_NAME_BYTES`] together are tried by
/// no set: each set's parses would hold them for every file. At the bound,
/// they are.
#[test]
fn names_past_the_byte_bound_are_not_tried() {
    for (bytes, tried) in [(MOST_NAME_BYTES, true), (MOST_NAME_BYTES + 1, false)] {
        let tmp = TempDir::new().unwrap();
        // A name the build may add (`*_OR_GREATER`), of `bytes` bytes.
        let name = format!("{}_OR_GREATER", "N".repeat(bytes - "_OR_GREATER".len()));
        let proj = project(
            tmp.path(),
            "",
            &[(
                "A.fs",
                &format!("module A\n#if {name}\n#endif\nlet a = 1\n"),
            )],
        );
        let mut ws = Workspace::default();
        let mut sema = SemanticState::new();
        let docs = Vfs::new();
        let found = verdict(&mut sema, &mut ws, &docs, &proj);
        assert_eq!(
            matches!(found, Some(SymbolSetsVerdict::Tried { .. })),
            tried,
            "{bytes} bytes: {found:?}"
        );
    }
}

/// Twenty names typed one after another: only the last one's sets are held.
#[test]
fn a_renamed_symbol_drops_its_sets_folds() {
    let tmp = TempDir::new().unwrap();
    let proj = project(tmp.path(), "", &[("A.fs", "")]);
    let uri =
        <lsp_types::Uri as crate::uri::UriExt>::from_file_path(tmp.path().join("A.fs")).unwrap();
    let mut ws = Workspace::default();
    let mut sema = SemanticState::new();
    let mut docs = Vfs::new();
    for i in 1..=20 {
        docs.insert(
            uri.clone(),
            format!("#if NET{}_0\nlet a = 1\n#endif\n", i + 20),
        );
        let Some(SymbolSetsVerdict::Tried { names }) = verdict(&mut sema, &mut ws, &docs, &proj)
        else {
            panic!("tried")
        };
        for set in every_set(&names) {
            never_superseded(sema.resolved_prefix_in(
                &proj,
                &set,
                usize::MAX,
                &mut ws,
                &docs,
                &Watch::unwatched(),
            ));
        }
        let held = |keys: Vec<&FoldKey>| {
            keys.iter()
                .filter(|key| key.symbols != SymbolSet::served())
                .count()
        };
        assert_eq!(held(sema.project_parses.keys().collect()), 2);
        assert_eq!(held(sema.resolved_projects.keys().collect()), 2);
        assert_eq!(held(sema.prev_resolved.keys().collect()), 2);
    }
}

/// Whatever symbols are defined, the names a parse looks up are among those
/// the scan finds, for lines in any order: strings and comments left open,
/// directives in them, odd spacing, lone carriage returns, bad conditions.
#[test]
fn the_scan_finds_every_name_a_parse_reads() {
    const LINES: [&str; 28] = [
        "#if A",
        "#if B && C",
        "#if !A || (C && B)",
        "#elif C",
        "#elif B || A",
        "#else",
        "#endif",
        "  #if B",
        "\t#elif A // x",
        "#if(A)",
        "#if A B",
        "#if",
        "#if // C",
        "\"\"\"",
        "\"",
        "(*",
        "*)",
        "let x = 1",
        "$\"{",
        "}\"",
        "$$\"\"\"{{",
        "// #if A",
        "x #if A",
        "#nowarn \"40\"",
        "#if A // B",
        "#if !A (* B *) C",
        "x #elif B @",
        "#if \u{e9} || A'",
    ];
    let names = ["A", "B", "C", "\u{e9}", "A'"];
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let (mut read, mut more) = (0u64, 0u64);
    for _ in 0..20_000 {
        let mut text = String::from(if next(20) == 0 { "\u{feff}" } else { "" });
        for _ in 0..1 + next(9) {
            text.push_str(LINES[next(LINES.len())]);
            text.push_str(["\n", "\n", "\r\n", "\r"][next(4)]);
        }
        let found = names_in_conditions(&text);
        for bits in 0..32u32 {
            let symbols: HashSet<String> = names
                .iter()
                .enumerate()
                .filter(|(i, _)| bits & (1 << i) != 0)
                .map(|(_, n)| n.to_string())
                .collect();
            for lang in [
                borzoi_cst::language_version::LanguageVersion::MIN,
                borzoi_cst::language_version::LanguageVersion::Preview,
            ] {
                let queried =
                    borzoi_cst::directives::preprocess_at(&text, &symbols, lang).queried_symbols;
                assert!(queried.is_subset(&found), "{queried:?} {found:?} {text:?}");
                read += u64::from(!queried.is_empty());
                more += u64::from(queried.len() < found.len());
            }
        }
    }
    eprintln!("read names: {read}; found more than read: {more}");
    assert!(read > 0 && more > 0);
}
