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
use crate::inbox::never_superseded;
use crate::parses::{MOST_VARIANTS, ParseMemo};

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
    /// Projects whose sets would take too many parses.
    too_dear: u64,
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
    let found =
        never_superseded(sema.symbol_sets(&proj, &mut ws, &docs, &watch, &mut Effort::default()));
    let (names, sets) = match found {
        SymbolSets::Found { names, sets } => (names, sets),
        SymbolSets::TooDear { names, parses } => {
            prop_assert!(parses > 4 * case.files.len() + SPARE_WORK);
            for name in &names {
                prop_assert!(!served.decided.names(name));
            }
            exercised.too_dear += 1;
            return Ok(());
        }
        SymbolSets::TooMany { names } => {
            prop_assert!(names.len() > MOST_UNDECIDED_NAMES);
            for name in &names {
                prop_assert!(!served.decided.names(name));
            }
            exercised.too_many += 1;
            return Ok(());
        }
        SymbolSets::Refused(refusal) => {
            return Err(TestCaseError::fail(format!("refused: {refusal:?}")));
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
                if i == 0 && names.contains(read) {
                    read_under_first.insert(read.clone());
                }
            }
        }
    }
    if names.is_empty() {
        exercised.none += 1;
    } else {
        exercised.found += 1;
        if read_under_first.len() < names.len() {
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
        e.none > 0
            && e.found > 0
            && e.found_later > 0
            && e.too_many > 0
            && e.too_dear > 0
            && e.elif > 0,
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

fn symbol_sets_of(proj: &Path) -> SymbolSets {
    let mut ws = Workspace::default();
    let mut sema = SemanticState::new();
    never_superseded(sema.symbol_sets(
        proj,
        &mut ws,
        &Vfs::new(),
        &Watch::unwatched(),
        &mut Effort::default(),
    ))
}

/// Where the project's own defines are unknown, a set can't give a name a
/// value, so the names can't be closed, however many a file reads.
#[test]
fn unknown_defines_refuse() {
    let tmp = TempDir::new().unwrap();
    let proj = project(
        tmp.path(),
        "<Refused>$([System.String]::Copy('x'))</Refused><DefineConstants Condition=\"'$(Refused)' == 'x'\">FOO</DefineConstants>",
        &[(
            "A.fs",
            "#if NET8_0 || TRACE || NULLABLE || NET472 || NET6_0 || NET7_0\nlet a = 1\n#endif\n",
        )],
    );
    assert!(matches!(
        symbol_sets_of(&proj),
        SymbolSets::Refused(FoldRefusal::UndecidedSymbols { .. })
    ));
}

/// A Compile item that can't be read refuses as the fold does, whatever
/// the sets.
#[test]
fn a_missing_file_refuses() {
    let tmp = TempDir::new().unwrap();
    let proj = project(
        tmp.path(),
        "",
        &[("A.fs", "#if NET8_0\nlet a = 1\n#endif\n")],
    );
    let compile = "<Compile Include=\"A.fs\" /><Compile Include=\"Missing.fs\" />";
    std::fs::write(
        &proj,
        format!("<Project><ItemGroup>{compile}</ItemGroup></Project>"),
    )
    .unwrap();
    let found = symbol_sets_of(&proj);
    assert!(
        matches!(&found, SymbolSets::Refused(refusal) if !matches!(refusal, FoldRefusal::UndecidedSymbols { .. })),
        "{found:?}"
    );
}

/// Sets that hold more than four parses per file, and a few more, are too
/// dear: two files that each read 5 names in directives of their own are
/// parsed under all 32 sets each. One such file alone is not, and neither
/// are two whose names are read in one `||`, which stops reading at the
/// first name defined, so their files are parsed only 6 times each.
#[test]
fn too_many_parses_are_too_dear() {
    let apart = "#if NET8_0\n#endif\n#if TRACE\n#endif\n#if NULLABLE\n#endif\n#if NET472\n#endif\n#if NET6_0\nlet a = 1\n#endif\n";
    let either = "#if NET8_0 || TRACE || NULLABLE || NET472 || NET6_0\nlet a = 1\n#endif\n";
    let found = |files: &[(&str, &str)]| {
        let tmp = TempDir::new().unwrap();
        let proj = project(tmp.path(), "", files);
        symbol_sets_of(&proj)
    };
    let one = found(&[("A.fs", apart), ("B.fs", "let b = 1\n")]);
    assert!(
        matches!(&one, SymbolSets::Found { sets, .. } if sets.len() == 32),
        "{one:?}"
    );
    let two = found(&[("A.fs", either), ("B.fs", either)]);
    assert!(
        matches!(&two, SymbolSets::Found { sets, .. } if sets.len() == 32),
        "{two:?}"
    );
    let dear = found(&[("A.fs", apart), ("B.fs", apart)]);
    assert!(
        matches!(&dear, SymbolSets::TooDear { names, parses } if *parses > 4 * 2 + SPARE_WORK && names.len() == 5),
        "{dear:?}"
    );
}

/// How a search over a file's text ends.
#[derive(Debug, Clone, Copy)]
enum Ending {
    Found,
    TooMany,
    TooDear,
    Interrupted,
}

/// The text of `A.fs` (and of `B.fs`, which only the too-dear ending
/// reads names in) for the `i`th name typed, which ends each search as
/// `ending` says.
fn texts(i: usize, ending: Ending) -> (String, String) {
    let new = format!("#if NET{}_0\nlet a = 1\n#endif\n", i + 20);
    let others = |names: &[&str]| -> String {
        names
            .iter()
            .map(|name| format!("#if {name}\n#endif\n"))
            .collect()
    };
    match ending {
        Ending::Found | Ending::Interrupted => (new, "let b = 1\n".to_string()),
        Ending::TooMany => (
            new + &others(&["TRACE", "NULLABLE", "NET472", "NET6_0", "NETSTANDARD2_0"]),
            "let b = 1\n".to_string(),
        ),
        Ending::TooDear => {
            let four = others(&["TRACE", "NULLABLE", "NET472", "NET6_0"]);
            (new.clone() + &four, new + &four)
        }
    }
}

/// A watch that stops at its first checkpoint: the request it watches for
/// is cancelled.
fn stopped() -> Watch {
    let (sender, inbox) = crate::inbox::channel(16);
    let (step, _) = inbox.begin_step(16);
    let watch = step.for_requests([lsp_server::RequestId::from(1)]);
    sender
        .send(lsp_server::Message::Notification(
            lsp_server::Notification::new(
                "$/cancelRequest".to_string(),
                lsp_types::CancelParams {
                    id: lsp_types::NumberOrString::Number(1),
                },
            ),
        ))
        .unwrap();
    assert!(watch.check().is_err(), "the watch stops");
    watch
}

/// Twenty names typed one after another, the searches ending each way, the
/// folds of each set folded, and the project's folds and each file's parses
/// stay within their bounds.
#[test]
fn twenty_names_stay_within_the_bounds() {
    for ending in [
        Ending::Found,
        Ending::TooMany,
        Ending::TooDear,
        Ending::Interrupted,
    ] {
        let tmp = TempDir::new().unwrap();
        let proj = project(tmp.path(), "", &[("A.fs", ""), ("B.fs", "")]);
        let paths = [tmp.path().join("A.fs"), tmp.path().join("B.fs")];
        let uri =
            |path: &Path| <lsp_types::Uri as crate::uri::UriExt>::from_file_path(path).unwrap();
        let mut ws = Workspace::default();
        let mut sema = SemanticState::new();
        let mut docs = Vfs::new();
        for i in 1..=20 {
            let (a, b) = texts(i, ending);
            docs.insert(uri(&paths[0]), a);
            docs.insert(uri(&paths[1]), b);
            let watch = match ending {
                Ending::Interrupted if i % 2 == 0 => stopped(),
                _ => Watch::unwatched(),
            };
            let Ok(found) = sema.symbol_sets(&proj, &mut ws, &docs, &watch, &mut Effort::default())
            else {
                continue;
            };
            match (ending, &found) {
                (Ending::Found | Ending::Interrupted, SymbolSets::Found { sets, .. }) => {
                    for set in sets {
                        let _ = never_superseded(sema.resolved_prefix_in(
                            &proj,
                            set,
                            usize::MAX,
                            &mut ws,
                            &docs,
                            &Watch::unwatched(),
                            None,
                        ));
                    }
                }
                (Ending::TooMany, SymbolSets::TooMany { .. })
                | (Ending::TooDear, SymbolSets::TooDear { .. }) => {}
                _ => panic!("{ending:?} at {i}: {found:?}"),
            }
        }
        let id = ProjectId::new(&proj);
        let of_project = |keys: Vec<&FoldKey>| {
            keys.into_iter()
                .filter(|key| key.project == id && key.symbols != SymbolSet::served())
                .count()
        };
        for (cache, held) in [
            ("parses", of_project(sema.project_parses.keys().collect())),
            (
                "resolved",
                of_project(sema.resolved_projects.keys().collect()),
            ),
            ("previous", of_project(sema.prev_resolved.keys().collect())),
            (
                "refusals",
                of_project(sema.observed_fold_refusals.keys().collect()),
            ),
        ] {
            assert!(held <= MOST_SETS, "{ending:?}: {held} {cache}");
        }
        for path in &paths {
            let variants = sema
                .file_parses
                .iter()
                .find(|(cached, _)| crate::paths::paths_equal(cached, path))
                .map_or(0, |(_, variants)| variants.len());
            assert!(variants <= MOST_VARIANTS, "{ending:?}: {variants} variants");
            assert!(sema.parses.held(path) <= MOST_VARIANTS, "{ending:?}: memo");
        }
    }
}

/// A search repeated right after one that found 32 sets parses nothing, and
/// folds none of them again: the bounds hold all that the first one made,
/// and the second starts from the names the first found.
#[test]
fn a_repeated_search_parses_nothing() {
    // One `&&` chain, which stops reading at the first name undefined, so
    // each round of the search finds one more name, and the sets of the
    // earlier rounds are used before the last round's.
    let five = "#if NET8_0 && TRACE && NULLABLE && NET472 && NET6_0\nlet a = 1\n#endif\n";
    let tmp = TempDir::new().unwrap();
    let proj = project(tmp.path(), "", &[("A.fs", five), ("B.fs", "let b = 1\n")]);
    let mut ws = Workspace::default();
    let mut sema = SemanticState::new();
    let docs = Vfs::new();
    let watch = Watch::unwatched();
    let first =
        never_superseded(sema.symbol_sets(&proj, &mut ws, &docs, &watch, &mut Effort::default()));
    assert!(
        matches!(&first, SymbolSets::Found { sets, .. } if sets.len() == MOST_SETS),
        "{first:?}"
    );
    let SymbolSets::Found { sets, .. } = &first else {
        unreachable!()
    };
    let built: Vec<crate::semantic::ProjectParses> = sets
        .iter()
        .map(|set| {
            sema.project_parses[&FoldKey::new(&proj, set)]
                .parses
                .clone()
        })
        .collect();
    sema.parses.begin_generation();
    let again =
        never_superseded(sema.symbol_sets(&proj, &mut ws, &docs, &watch, &mut Effort::default()));
    assert_eq!(again, first);
    assert_eq!(sema.parses.end_generation().parsed, 0);
    for (set, built) in sets.iter().zip(&built) {
        assert!(
            sema.project_parses[&FoldKey::new(&proj, set)]
                .parses
                .is_same_build(built),
            "the set's fold is the one the first search built: {set:?}"
        );
    }
}

/// A search starts from the names the last one found, and starts again from
/// none where one of them is no longer read: an edit that removes the last
/// read of a name halves the sets.
#[test]
fn removing_the_last_read_of_a_name_halves_the_sets() {
    let tmp = TempDir::new().unwrap();
    let proj = project(tmp.path(), "", &[("A.fs", "")]);
    let uri =
        <lsp_types::Uri as crate::uri::UriExt>::from_file_path(&tmp.path().join("A.fs")).unwrap();
    let mut ws = Workspace::default();
    let mut sema = SemanticState::new();
    let mut docs = Vfs::new();
    let watch = Watch::unwatched();
    let mut sets_of = |docs: &Vfs| match never_superseded(sema.symbol_sets(
        &proj,
        &mut ws,
        docs,
        &watch,
        &mut Effort::default(),
    )) {
        SymbolSets::Found { names, sets } => (names.len(), sets.len()),
        other => panic!("{other:?}"),
    };
    docs.insert(
        uri.clone(),
        "#if NET8_0\n#endif\n#if TRACE\n#endif\n".to_string(),
    );
    assert_eq!(sets_of(&docs), (2, 4));
    docs.insert(uri, "#if NET8_0\n#endif\n".to_string());
    assert_eq!(sets_of(&docs), (1, 2));
}

/// A project whose files read no undecided name has the one set it is
/// served under.
#[test]
fn no_undecided_name_is_the_served_set() {
    let tmp = TempDir::new().unwrap();
    let proj = project(
        tmp.path(),
        "<DefineConstants>FOO</DefineConstants>",
        &[("A.fs", "#if FOO\nlet a = 1\n#endif\n")],
    );
    assert_eq!(
        symbol_sets_of(&proj),
        SymbolSets::Found {
            names: BTreeSet::new(),
            sets: vec![SymbolSet::served()],
        }
    );
}
